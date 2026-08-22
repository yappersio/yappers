use hub_core::{
    governance::RootGovernanceEnvelope,
    ids::{AccountId, GovernanceOpId, IrohEndpointId},
    packet::PacketEnvelope,
    receipt::Receipt,
};
use hub_viewbase::{
    ArtifactAuthorityEvaluationError, CompleteGovernance, ManifestCatalog, PacketCarriagePolicy,
    PreparedArtifactAuthorityEvaluation, TrustedManifestAnchor, ValidatedArtifactGovernance,
    ValidatedGovernanceClosure, evaluate_packet_artifact_authority,
    evaluate_standalone_receipt_authorship, validate_complete_governance,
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
    #[error(transparent)]
    Evaluation(#[from] ArtifactAuthorityEvaluationError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    PeerDelta(#[from] PeerGovernanceDeltaPrepareError),
    #[error(transparent)]
    PeerStore(#[from] PeerGovernanceStoreError),
}

impl PeerGovernanceRepository<'_> {
    /// Prepares direct packet authority ingress without writing peer authority.
    pub fn prepare_direct_packet_artifact_authority_ingress(
        &self,
        local_account: AccountId,
        packet: &PacketEnvelope,
        artifact_governance: &ValidatedArtifactGovernance,
        authenticated_endpoint: IrohEndpointId,
    ) -> Result<PreparedArtifactAuthorityIngress, ArtifactAuthorityIngressPrepareError> {
        if local_account != packet.to_account {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidScope);
        }
        self.prepare_current_ingress(
            local_account,
            packet.from_account,
            artifact_governance,
            |catalog, durable_frontier, current_anchor| {
                evaluate_packet_artifact_authority(
                    packet,
                    artifact_governance,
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
        artifact_governance: &ValidatedArtifactGovernance,
    ) -> Result<PreparedArtifactAuthorityIngress, ArtifactAuthorityIngressPrepareError> {
        if local_account != packet.to_account {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidScope);
        }
        self.prepare_current_ingress(
            local_account,
            packet.from_account,
            artifact_governance,
            |catalog, durable_frontier, current_anchor| {
                evaluate_packet_artifact_authority(
                    packet,
                    artifact_governance,
                    catalog,
                    durable_frontier,
                    current_anchor,
                    PacketCarriagePolicy::MailboxStored,
                )
            },
        )
    }

    /// Prepares receipt authorship from historical evidence only.
    ///
    /// Packet/delivery/revision binding remains an outbox concern because it
    /// requires the exact stored packet row.
    pub fn prepare_standalone_historical_receipt_authorship(
        &self,
        local_account: AccountId,
        receipt: &Receipt,
        artifact_governance: &ValidatedArtifactGovernance,
    ) -> Result<ValidatedGovernanceClosure, ArtifactAuthorityIngressPrepareError> {
        if local_account != receipt.unsigned.sender_account {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidScope);
        }
        evaluate_standalone_receipt_authorship(receipt, artifact_governance).map_err(Into::into)
    }

    fn prepare_current_ingress<F>(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        artifact_governance: &ValidatedArtifactGovernance,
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
        let current = artifact_governance
            .current()
            .ok_or(ArtifactAuthorityEvaluationError::MissingCurrentCarriage)?;
        let historical = artifact_governance.historical();
        let mut catalog = current.manifest_catalog().clone();
        let anchor = current.trusted_manifest_anchor().clone();
        if historical.manifest().manifest_id != current.manifest().manifest_id {
            catalog
                .validate_and_insert_from_trusted_anchor_token(historical.manifest(), &anchor)?;
        }
        let historical_operations = historical.operations().to_vec();
        let historical_governance = historical.complete_governance().clone();
        let delta = self.prepare_merge(local_account, peer_account, current.operations())?;
        self.insert_durable_ancestor(
            &mut catalog,
            &anchor,
            local_account,
            peer_account,
            delta.expected_cas(),
        )?;
        let evaluation = evaluate(&catalog, delta.expected_cas(), &anchor)?;
        let proposed_frontier = delta.proposed_frontier().clone();
        let peer_delta = (delta.expected_cas() != delta.proposed_cas()).then_some(delta);
        Ok(PreparedArtifactAuthorityIngress {
            evaluation,
            peer_delta,
            local_account,
            peer_account,
            proposed_frontier,
            historical_governance,
            manifests: catalog,
            historical_operations,
        })
    }

    fn insert_durable_ancestor(
        &self,
        catalog: &mut ManifestCatalog,
        anchor: &TrustedManifestAnchor,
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
        if manifest.manifest_id != anchor.manifest_id() {
            let _ = catalog.validate_and_insert_from_trusted_anchor_token(&manifest, anchor);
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
