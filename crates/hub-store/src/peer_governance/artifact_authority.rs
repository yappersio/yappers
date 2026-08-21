use hub_core::{
    governance::RootGovernanceEnvelope,
    ids::{AccountId, GovernanceOpId, IrohEndpointId},
    manifest_authority::ManifestAuthorityCommitment,
    packet::PacketEnvelope,
    receipt::Receipt,
    sender_authority::{ArtifactAuthorityCarrier, FinalizedArtifactAuthorityEvidence},
};
use hub_viewbase::{
    ArtifactAuthorityEvaluationError, CompleteGovernance, ManifestCatalog, PacketCarriagePolicy,
    PreparedArtifactAuthorityEvaluation, ReceiptCarriagePolicy, TrustedHistoricalManifest,
    TrustedManifestAnchor, evaluate_packet_artifact_authority, evaluate_receipt_carriage_authority,
    evaluate_receipt_settlement_authority, evaluate_standalone_receipt_authorship,
    validate_complete_governance,
};
use redb::WriteTransaction;

use super::{
    PeerGovernanceDeltaApplyError, PeerGovernanceDeltaApplyOutcome,
    PeerGovernanceDeltaPrepareError, PeerGovernanceRepository, PeerGovernanceStoreError,
    PreparedPeerGovernanceDelta, frontier_in_write,
    prepared_delta::{apply_prepared_in_write, manifest_snapshot},
};

/// Verified artifact authority and an optional durable peer-governance transition.
///
/// This value performs no write. Its peer delta, when present, is applied only by
/// the caller's enclosing durable transaction.
#[derive(Debug)]
pub struct PreparedArtifactAuthorityIngress {
    evaluation: PreparedArtifactAuthorityEvaluation,
    peer_delta: Option<PreparedPeerGovernanceDelta>,
    local_account: AccountId,
    peer_account: AccountId,
    proposed_frontier: hub_core::peer_governance::PeerGovernanceFrontier,
    historical_governance: CompleteGovernance,
    manifests: ManifestCatalog,
    historical_operations: Vec<RootGovernanceEnvelope>,
}

/// Content-only authority view held by a prepared artifact ingress.
///
/// `historical_governance_heads` is the immutable M0 authorization basis for
/// content signatures. `proposed_frontier` is the M1 peer-governance state
/// that must be installed and asserted in the same durable write.
pub(crate) struct PreparedContentAuthority<'a> {
    local_account: AccountId,
    peer_account: AccountId,
    historical_governance: &'a CompleteGovernance,
    historical_governance_heads: &'a [GovernanceOpId],
    proposed_frontier: &'a hub_core::peer_governance::PeerGovernanceFrontier,
}

impl PreparedArtifactAuthorityIngress {
    #[must_use]
    pub const fn evaluation(&self) -> &PreparedArtifactAuthorityEvaluation {
        &self.evaluation
    }

    #[must_use]
    pub const fn peer_delta(&self) -> Option<&PreparedPeerGovernanceDelta> {
        self.peer_delta.as_ref()
    }

    /// Exact peer-governance frontier that will be current when this ingress is applied.
    #[must_use]
    pub const fn proposed_governance_frontier(
        &self,
    ) -> &hub_core::peer_governance::PeerGovernanceFrontier {
        &self.proposed_frontier
    }

    #[must_use]
    pub const fn historical_governance(&self) -> &CompleteGovernance {
        &self.historical_governance
    }

    #[must_use]
    pub fn manifests(&self) -> &ManifestCatalog {
        &self.manifests
    }

    #[must_use]
    pub fn historical_operations(&self) -> &[RootGovernanceEnvelope] {
        &self.historical_operations
    }

    #[must_use]
    pub fn historical_governance_heads(&self) -> &[GovernanceOpId] {
        self.historical_governance
            .reduction()
            .governance_heads
            .as_slice()
    }

    #[must_use]
    pub(crate) fn content_authority(&self) -> PreparedContentAuthority<'_> {
        PreparedContentAuthority {
            local_account: self.local_account,
            peer_account: self.peer_account,
            historical_governance: &self.historical_governance,
            historical_governance_heads: self.historical_governance_heads(),
            proposed_frontier: &self.proposed_frontier,
        }
    }
}

impl PreparedContentAuthority<'_> {
    #[must_use]
    pub(crate) fn historical_governance(&self) -> &CompleteGovernance {
        self.historical_governance
    }

    #[must_use]
    pub(crate) fn room_authority_guard(&self) -> Option<crate::RoomAccountAuthorityGuard> {
        if self.historical_governance.reduction().account_id != self.peer_account
            || self.proposed_frontier.local_account != self.local_account
            || self.proposed_frontier.peer_account != self.peer_account
        {
            return None;
        }
        Some(crate::RoomAccountAuthorityGuard::peer(
            self.local_account,
            self.peer_account,
            self.historical_governance_heads.to_vec(),
            self.proposed_frontier.clone(),
        ))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ArtifactAuthorityIngressPrepareError {
    #[error("artifact authority ingress scope is invalid")]
    InvalidScope,
    #[error("artifact authority current candidate is invalid")]
    InvalidCurrentCandidate,
    #[error(transparent)]
    Evaluation(#[from] ArtifactAuthorityEvaluationError),
    #[error(transparent)]
    PeerDelta(#[from] PeerGovernanceDeltaPrepareError),
    #[error(transparent)]
    PeerStore(#[from] PeerGovernanceStoreError),
}

struct CurrentCandidate {
    catalog: ManifestCatalog,
    anchor: TrustedManifestAnchor,
    operations: Vec<RootGovernanceEnvelope>,
}

struct HistoricalCandidate {
    catalog: ManifestCatalog,
    anchor: TrustedManifestAnchor,
}

impl PeerGovernanceRepository<'_> {
    /// Prepares direct packet authority ingress without writing peer authority.
    pub fn prepare_direct_packet_artifact_authority_ingress(
        &self,
        local_account: AccountId,
        packet: &PacketEnvelope,
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
        authenticated_endpoint: IrohEndpointId,
    ) -> Result<PreparedArtifactAuthorityIngress, ArtifactAuthorityIngressPrepareError> {
        if local_account != packet.to_account {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidScope);
        }
        self.prepare_current_ingress(
            local_account,
            packet.from_account,
            carrier,
            evidence,
            |catalog, durable_frontier, current_anchor| {
                evaluate_packet_artifact_authority(
                    packet,
                    carrier,
                    evidence,
                    catalog,
                    durable_frontier,
                    current_anchor,
                    PacketCarriagePolicy::Direct {
                        authenticated_endpoint,
                    },
                )
            },
        )
    }

    /// Prepares mailbox-delivered packet authority ingress without writing peer authority.
    pub fn prepare_mailbox_packet_artifact_authority_ingress(
        &self,
        local_account: AccountId,
        packet: &PacketEnvelope,
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedArtifactAuthorityIngress, ArtifactAuthorityIngressPrepareError> {
        if local_account != packet.to_account {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidScope);
        }
        self.prepare_current_ingress(
            local_account,
            packet.from_account,
            carrier,
            evidence,
            |catalog, durable_frontier, current_anchor| {
                evaluate_packet_artifact_authority(
                    packet,
                    carrier,
                    evidence,
                    catalog,
                    durable_frontier,
                    current_anchor,
                    PacketCarriagePolicy::MailboxStored,
                )
            },
        )
    }

    /// Prepares receipt carriage authority without writing peer authority.
    pub fn prepare_receipt_carriage_artifact_authority_ingress(
        &self,
        local_account: AccountId,
        receipt: &Receipt,
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
        policy: ReceiptCarriagePolicy,
    ) -> Result<PreparedArtifactAuthorityIngress, ArtifactAuthorityIngressPrepareError> {
        if local_account != receipt.unsigned.sender_account {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidScope);
        }
        self.prepare_current_ingress(
            local_account,
            receipt.unsigned.receiver_account,
            carrier,
            evidence,
            |catalog, durable_frontier, current_anchor| {
                evaluate_receipt_carriage_authority(
                    receipt,
                    carrier,
                    evidence,
                    catalog,
                    durable_frontier,
                    current_anchor,
                    policy,
                )
            },
        )
    }

    /// Prepares historical receipt settlement authority. Settlement has no current
    /// carriage CAS and never produces a peer-governance delta.
    pub fn prepare_historical_receipt_settlement_authority(
        &self,
        packet: &PacketEnvelope,
        receipt: &Receipt,
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<TrustedHistoricalManifest, ArtifactAuthorityIngressPrepareError> {
        let candidate = historical_candidate_from_evidence(
            carrier,
            evidence,
            carrier.historical_evidence_ref,
            receipt.unsigned.receiver_account,
        )?;
        evaluate_receipt_settlement_authority(
            packet,
            receipt,
            carrier,
            evidence,
            &candidate.catalog,
            &candidate.anchor,
        )
        .map_err(Into::into)
    }

    /// Prepares receipt authorship from historical evidence only.
    ///
    /// Packet/delivery/revision binding remains an outbox concern because it
    /// requires the exact stored packet row.
    pub fn prepare_standalone_historical_receipt_authorship(
        &self,
        local_account: AccountId,
        receipt: &Receipt,
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<TrustedHistoricalManifest, ArtifactAuthorityIngressPrepareError> {
        if local_account != receipt.unsigned.sender_account {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidScope);
        }
        let candidate = historical_candidate_from_evidence(
            carrier,
            evidence,
            carrier.historical_evidence_ref,
            receipt.unsigned.receiver_account,
        )?;
        evaluate_standalone_receipt_authorship(
            receipt,
            carrier,
            evidence,
            &candidate.catalog,
            &candidate.anchor,
        )
        .map_err(Into::into)
    }

    fn prepare_current_ingress<F>(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        carrier: &ArtifactAuthorityCarrier,
        evidence: &FinalizedArtifactAuthorityEvidence,
        evaluate: F,
    ) -> Result<PreparedArtifactAuthorityIngress, ArtifactAuthorityIngressPrepareError>
    where
        F: FnOnce(
            &ManifestCatalog,
            &hub_viewbase::GovernanceCasSnapshot,
            &TrustedManifestAnchor,
        )
            -> Result<PreparedArtifactAuthorityEvaluation, ArtifactAuthorityEvaluationError>,
    {
        let current_ref = carrier
            .current
            .as_ref()
            .ok_or(ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?
            .evidence_ref;
        let mut candidate =
            current_candidate_from_evidence(carrier, evidence, current_ref, peer_account)?;
        let historical_operations =
            closure_operations(carrier, evidence, carrier.historical_evidence_ref)?;
        let historical_governance =
            validate_complete_governance(peer_account, &historical_operations)
                .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
        let delta = self.prepare_merge(local_account, peer_account, &candidate.operations)?;
        self.insert_durable_ancestor(
            &mut candidate,
            local_account,
            peer_account,
            delta.expected_cas(),
        )?;
        let evaluation = evaluate(&candidate.catalog, delta.expected_cas(), &candidate.anchor)?;
        let proposed_frontier = delta.proposed_frontier().clone();
        let peer_delta = (delta.expected_cas() != delta.proposed_cas()).then_some(delta);
        Ok(PreparedArtifactAuthorityIngress {
            evaluation,
            peer_delta,
            local_account,
            peer_account,
            proposed_frontier,
            historical_governance,
            manifests: candidate.catalog,
            historical_operations,
        })
    }

    fn insert_durable_ancestor(
        &self,
        candidate: &mut CurrentCandidate,
        local_account: AccountId,
        peer_account: AccountId,
        expected_cas: &hub_viewbase::GovernanceCasSnapshot,
    ) -> Result<(), ArtifactAuthorityIngressPrepareError> {
        let Some(snapshot) = self.snapshot(local_account, peer_account)? else {
            if *expected_cas != hub_viewbase::GovernanceCasSnapshot::Absent {
                return Err(PeerGovernanceDeltaPrepareError::CurrentConflict.into());
            }
            return Ok(());
        };
        let complete = validate_complete_governance(peer_account, &snapshot.operations)
            .map_err(|_| PeerGovernanceDeltaPrepareError::CurrentConflict)?;
        let manifest = complete
            .authority_snapshot()
            .map_err(|_| PeerGovernanceDeltaPrepareError::CurrentConflict)?
            .manifest()
            .clone();
        if manifest_snapshot(&manifest)? != *expected_cas {
            return Err(PeerGovernanceDeltaPrepareError::CurrentConflict.into());
        }
        if manifest.manifest_id != candidate.anchor.manifest_id() {
            let _ = candidate
                .catalog
                .validate_and_insert_from_trusted_anchor_token(&manifest, &candidate.anchor);
        }
        Ok(())
    }

    pub(crate) fn apply_prepared_artifact_authority_in_write(
        &self,
        write: &WriteTransaction,
        prepared: &PreparedArtifactAuthorityIngress,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<PeerGovernanceDeltaApplyOutcome, PeerGovernanceDeltaApplyError> {
        let governance_cas = prepared.evaluation().governance_cas();
        let outcome = match prepared.peer_delta() {
            Some(delta) => {
                if delta.local_account() != local_account
                    || delta.peer_account() != peer_account
                    || delta.expected_cas() != governance_cas.expected()
                    || delta.proposed_cas() != governance_cas.proposed()
                {
                    return Err(PeerGovernanceDeltaApplyError::InvalidPrepared);
                }
                apply_prepared_in_write(write, delta)?
            }
            None => {
                if governance_cas.expected() != governance_cas.proposed()
                    || self.governance_cas_in_write(write, local_account, peer_account)?
                        != *governance_cas.expected()
                {
                    return Err(PeerGovernanceDeltaApplyError::CasChanged);
                }
                PeerGovernanceDeltaApplyOutcome::AlreadyCurrent
            }
        };

        match prepared.peer_delta() {
            Some(_)
                if self.governance_commitment_cas_in_write(
                    write,
                    local_account,
                    peer_account,
                )? != *governance_cas.proposed() =>
            {
                return Err(PeerGovernanceDeltaApplyError::CasChanged);
            }
            None if self.governance_cas_in_write(write, local_account, peer_account)?
                != *governance_cas.proposed() =>
            {
                return Err(PeerGovernanceDeltaApplyError::CasChanged);
            }
            _ => {}
        }
        let frontier = frontier_in_write(write, local_account, peer_account)
            .map_err(|_| PeerGovernanceDeltaApplyError::Corrupt)?
            .ok_or(PeerGovernanceDeltaApplyError::Corrupt)?;
        if frontier.local_account != local_account || frontier.peer_account != peer_account {
            return Err(PeerGovernanceDeltaApplyError::Corrupt);
        }
        if let Some(delta) = prepared.peer_delta()
            && frontier != *delta.proposed_frontier()
        {
            return Err(PeerGovernanceDeltaApplyError::CasChanged);
        }
        Ok(outcome)
    }
}

fn current_candidate_from_evidence(
    carrier: &ArtifactAuthorityCarrier,
    evidence: &FinalizedArtifactAuthorityEvidence,
    current_ref: u8,
    expected_account: AccountId,
) -> Result<CurrentCandidate, ArtifactAuthorityIngressPrepareError> {
    carrier
        .validate_shape()
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
    let current = carrier
        .evidence
        .as_slice()
        .get(usize::from(current_ref))
        .ok_or(ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
    if current.commitment.account_id != expected_account {
        return Err(ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate);
    }

    let operations = closure_operations(carrier, evidence, current_ref)?;
    let complete = validate_complete_governance(expected_account, &operations)
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
    let current_manifest = complete
        .authority_snapshot()
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?
        .manifest()
        .clone();
    if commitment_for(&current_manifest, &operations)? != current.commitment {
        return Err(ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate);
    }

    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(&current_manifest, &operations, &complete)
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
    let anchor = catalog
        .trusted_manifest_anchor(current_manifest.manifest_id)
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;

    for (index, slot) in carrier.evidence.as_slice().iter().enumerate() {
        let evidence_ref = u8::try_from(index)
            .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
        if evidence_ref == current_ref {
            continue;
        }
        if slot.commitment.account_id != expected_account {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate);
        }
        let historical_operations = closure_operations(carrier, evidence, evidence_ref)?;
        let historical = validate_complete_governance(expected_account, &historical_operations)
            .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
        let historical_manifest = historical
            .authority_snapshot()
            .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?
            .manifest()
            .clone();
        if commitment_for(&historical_manifest, &historical_operations)? != slot.commitment {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate);
        }
        catalog
            .validate_and_insert_from_trusted_anchor_token(&historical_manifest, &anchor)
            .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
    }

    Ok(CurrentCandidate {
        catalog,
        anchor,
        operations,
    })
}

fn historical_candidate_from_evidence(
    carrier: &ArtifactAuthorityCarrier,
    evidence: &FinalizedArtifactAuthorityEvidence,
    historical_ref: u8,
    expected_account: AccountId,
) -> Result<HistoricalCandidate, ArtifactAuthorityIngressPrepareError> {
    carrier
        .validate_shape()
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
    let historical = carrier
        .evidence
        .as_slice()
        .get(usize::from(historical_ref))
        .ok_or(ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
    if historical.commitment.account_id != expected_account {
        return Err(ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate);
    }
    let operations = closure_operations(carrier, evidence, historical_ref)?;
    let complete = validate_complete_governance(expected_account, &operations)
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
    let manifest = complete
        .authority_snapshot()
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?
        .manifest()
        .clone();
    if commitment_for(&manifest, &operations)? != historical.commitment {
        return Err(ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate);
    }
    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(&manifest, &operations, &complete)
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
    let anchor = catalog
        .trusted_manifest_anchor(manifest.manifest_id)
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)?;
    Ok(HistoricalCandidate { catalog, anchor })
}

fn closure_operations(
    carrier: &ArtifactAuthorityCarrier,
    evidence: &FinalizedArtifactAuthorityEvidence,
    evidence_ref: u8,
) -> Result<Vec<RootGovernanceEnvelope>, ArtifactAuthorityIngressPrepareError> {
    evidence
        .closure_for(carrier, evidence_ref)
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)
        .map(|closure| closure.iter().cloned().collect())
}

fn commitment_for(
    manifest: &hub_core::manifest::DeviceManifest,
    operations: &[RootGovernanceEnvelope],
) -> Result<ManifestAuthorityCommitment, ArtifactAuthorityIngressPrepareError> {
    ManifestAuthorityCommitment::from_manifest_and_envelopes(manifest, operations)
        .map_err(|_| ArtifactAuthorityIngressPrepareError::InvalidCurrentCandidate)
}
