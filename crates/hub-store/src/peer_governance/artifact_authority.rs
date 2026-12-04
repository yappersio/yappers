use hub_core::{
    codec::encode_canonical_body,
    ids::{AccountId, IrohEndpointId},
    packet::PacketEnvelope,
    receipt::Receipt,
    sender_authority::ArtifactSubject,
};
use hub_viewbase::{
    ArtifactAuthorityEvaluationError, GovernanceCasSnapshot, PacketCarriagePolicy,
    PreparedArtifactAuthorityEvaluation, ValidatedArtifactGovernance, ValidatedGovernanceClosure,
    evaluate_packet_artifact_authority, evaluate_standalone_receipt_authorship,
};
use redb::WriteTransaction;

use super::{
    PeerGovernanceDeltaApplyError, PeerGovernanceDeltaApplyOutcome,
    PeerGovernanceDeltaPrepareError, PeerGovernanceRepository, PeerGovernanceStoreError,
    PreparedPeerGovernanceDelta, frontier_in_write, prepared_delta::apply_prepared_in_write,
};

mod portable;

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
    artifact_subject: ArtifactSubject,
    packet_id: hub_core::ids::PacketId,
    proposed_frontier: hub_core::peer_governance::PeerGovernanceFrontier,
    digest: [u8; 32],
    _seal: PreparedArtifactAuthorityIngressSeal,
}

#[derive(Debug)]
struct PreparedArtifactAuthorityIngressSeal;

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
    pub const fn artifact_subject(&self) -> ArtifactSubject {
        self.artifact_subject
    }

    #[must_use]
    pub const fn packet_id(&self) -> hub_core::ids::PacketId {
        self.packet_id
    }

    #[must_use]
    pub const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    #[must_use]
    pub fn projected_peer_governance_evidence(&self) -> crate::AccountViewPeerGovernanceEvidence {
        let current = self
            .evaluation
            .current()
            .expect("prepared current artifact authority exists");
        crate::AccountViewPeerGovernanceEvidence {
            peer_account: self.peer_account,
            frontier: Some(self.proposed_frontier.clone()),
            operations: current.operations().to_vec(),
            manifests: vec![current.manifest().clone()],
        }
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
            packet.packet_id,
            artifact_governance,
            |durable_governance| {
                evaluate_packet_artifact_authority(
                    packet,
                    artifact_governance,
                    durable_governance,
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
            packet.packet_id,
            artifact_governance,
            |durable_governance| {
                evaluate_packet_artifact_authority(
                    packet,
                    artifact_governance,
                    durable_governance,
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
    ) -> Result<
        (
            hub_crypto::VerifiedReceipt,
            hub_core::manifest::ActiveDeviceEntry,
        ),
        ArtifactAuthorityIngressPrepareError,
    > {
        if local_account != receipt.unsigned.sender_account {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidScope);
        }
        evaluate_standalone_receipt_authorship(receipt, artifact_governance).map_err(Into::into)
    }

    fn prepare_current_ingress<F>(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        packet_id: hub_core::ids::PacketId,
        artifact_governance: &ValidatedArtifactGovernance,
        evaluate: F,
    ) -> Result<PreparedArtifactAuthorityIngress, ArtifactAuthorityIngressPrepareError>
    where
        F: FnOnce(
            Option<&ValidatedGovernanceClosure>,
        )
            -> Result<PreparedArtifactAuthorityEvaluation, ArtifactAuthorityEvaluationError>,
    {
        let current = artifact_governance
            .current()
            .ok_or(ArtifactAuthorityEvaluationError::MissingCurrentCarriage)?;
        // A packet sender's governance is kept only beside a relationship reservation: a friend
        // request's in the write that stages it, any other packet's from an accepted contact.
        let delta =
            self.prepare_relationship_merge_validated(local_account, peer_account, current)?;
        let evaluation = evaluate(delta.expected_governance())?;
        // The packet's current authority must be what is stored, up to the stored copy of a
        // re-signed operation (finding #5) and activations the stored union voids (finding #4).
        if !delta
            .proposed_governance()
            .adds_only_void_activations(current)
        {
            return Err(PeerGovernanceDeltaPrepareError::CurrentConflict.into());
        }
        if artifact_governance.subject() != ArtifactSubject::packet(packet_id) {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidScope);
        }
        close_ingress(local_account, peer_account, packet_id, delta, evaluation)
    }

    pub(crate) fn apply_prepared_artifact_authority_in_write(
        &self,
        write: &WriteTransaction,
        prepared: &PreparedArtifactAuthorityIngress,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<PeerGovernanceDeltaApplyOutcome, PeerGovernanceDeltaApplyError> {
        if prepared.digest
            != derive_prepared_artifact_authority_ingress_digest(prepared)
                .map_err(|_| PeerGovernanceDeltaApplyError::InvalidPrepared)?
        {
            return Err(PeerGovernanceDeltaApplyError::InvalidPrepared);
        }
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
                    || frontier_in_write(write, local_account, peer_account)
                        .map_err(|_| PeerGovernanceDeltaApplyError::Corrupt)?
                        .as_ref()
                        != Some(&prepared.proposed_frontier)
                {
                    return Err(PeerGovernanceDeltaApplyError::CasChanged);
                }
                PeerGovernanceDeltaApplyOutcome::AlreadyCurrent
            }
        };

        let frontier = frontier_in_write(write, local_account, peer_account)
            .map_err(|_| PeerGovernanceDeltaApplyError::Corrupt)?
            .ok_or(PeerGovernanceDeltaApplyError::CasChanged)?;
        if frontier != *prepared.proposed_governance_frontier() {
            return Err(PeerGovernanceDeltaApplyError::CasChanged);
        }
        Ok(outcome)
    }
}

fn close_ingress(
    local_account: AccountId,
    peer_account: AccountId,
    packet_id: hub_core::ids::PacketId,
    delta: PreparedPeerGovernanceDelta,
    evaluation: PreparedArtifactAuthorityEvaluation,
) -> Result<PreparedArtifactAuthorityIngress, ArtifactAuthorityIngressPrepareError> {
    if evaluation.governance_cas().expected() != delta.expected_cas()
        || evaluation.governance_cas().proposed() != delta.proposed_cas()
    {
        return Err(PeerGovernanceDeltaPrepareError::CurrentConflict.into());
    }
    let proposed_frontier = delta.proposed_frontier().clone();
    let peer_delta = (delta.expected_cas() != delta.proposed_cas()).then_some(delta);
    let mut prepared = PreparedArtifactAuthorityIngress {
        evaluation,
        peer_delta,
        local_account,
        peer_account,
        artifact_subject: ArtifactSubject::packet(packet_id),
        packet_id,
        proposed_frontier,
        digest: [0; 32],
        _seal: PreparedArtifactAuthorityIngressSeal,
    };
    prepared.digest = derive_prepared_artifact_authority_ingress_digest(&prepared)?;
    Ok(prepared)
}
fn derive_prepared_artifact_authority_ingress_digest(
    prepared: &PreparedArtifactAuthorityIngress,
) -> Result<[u8; 32], ArtifactAuthorityIngressPrepareError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-artifact-authority-ingress.v1");
    digest_part(&mut hasher, prepared.local_account.as_bytes())?;
    digest_part(&mut hasher, prepared.peer_account.as_bytes())?;
    digest_part(&mut hasher, prepared.packet_id.as_bytes())?;
    digest_part(
        &mut hasher,
        &encode_canonical_body(&prepared.proposed_frontier).map_err(invalid_prepared_evidence)?,
    )?;
    digest_governance_closure(&mut hasher, prepared.evaluation.historical())?;
    match prepared.evaluation.current() {
        Some(current) => {
            digest_part(&mut hasher, &[1])?;
            digest_governance_closure(&mut hasher, current)?;
        }
        None => digest_part(&mut hasher, &[0])?,
    }
    digest_cas(&mut hasher, prepared.evaluation.governance_cas().expected())?;
    digest_cas(&mut hasher, prepared.evaluation.governance_cas().proposed())?;
    match prepared.peer_delta() {
        Some(delta) => {
            digest_part(&mut hasher, &[1])?;
            digest_part(&mut hasher, delta.digest())?;
        }
        None => digest_part(&mut hasher, &[0])?,
    }
    Ok(*hasher.finalize().as_bytes())
}

fn digest_governance_closure(
    hasher: &mut blake3::Hasher,
    closure: &ValidatedGovernanceClosure,
) -> Result<(), ArtifactAuthorityIngressPrepareError> {
    digest_part(hasher, closure.account_id().as_bytes())?;
    digest_part(
        hasher,
        &encode_canonical_body(closure.manifest()).map_err(invalid_prepared_evidence)?,
    )?;
    digest_part(
        hasher,
        &encode_canonical_body(closure.manifest_authority_commitment())
            .map_err(invalid_prepared_evidence)?,
    )?;
    digest_part(
        hasher,
        &u64::try_from(closure.operations().len())
            .map_err(|_| invalid_prepared_evidence(()))?
            .to_le_bytes(),
    )?;
    for operation in closure.operations() {
        digest_part(
            hasher,
            &encode_canonical_body(operation).map_err(invalid_prepared_evidence)?,
        )?;
    }
    Ok(())
}

fn digest_cas(
    hasher: &mut blake3::Hasher,
    snapshot: &GovernanceCasSnapshot,
) -> Result<(), ArtifactAuthorityIngressPrepareError> {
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
                    .map_err(|_| invalid_prepared_evidence(()))?
                    .to_le_bytes(),
            )?;
            for head in governance_heads.as_slice() {
                digest_part(hasher, head.as_bytes())?;
            }
            digest_part(hasher, commitment_fingerprint)
        }
    }
}

fn digest_part(
    hasher: &mut blake3::Hasher,
    bytes: &[u8],
) -> Result<(), ArtifactAuthorityIngressPrepareError> {
    hasher.update(
        &u64::try_from(bytes.len())
            .map_err(|_| invalid_prepared_evidence(()))?
            .to_le_bytes(),
    );
    hasher.update(bytes);
    Ok(())
}

fn invalid_prepared_evidence(_: impl std::fmt::Debug) -> ArtifactAuthorityIngressPrepareError {
    PeerGovernanceDeltaPrepareError::InvalidEvidence.into()
}
