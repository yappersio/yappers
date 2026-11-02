//! Certified mailbox packet proof and the existing durable peer-governance CAS share one authority owner.
use super::*;
use hub_crypto::mailbox::VerifiedPacketArtifact;

impl PeerGovernanceRepository<'_> {
    /// Uses portable root-to-packet verification instead of a live current-carriage signature.
    /// The proposed complete union still requires this exact signer active with unchanged authority.
    pub fn prepare_portable_packet_artifact_authority_ingress(
        &self,
        local: AccountId,
        artifact: &VerifiedPacketArtifact,
        historical: &ValidatedGovernanceClosure,
    ) -> Result<PreparedArtifactAuthorityIngress, ArtifactAuthorityIngressPrepareError> {
        let packet = artifact.packet();
        if packet.to_account != local || packet.from_account != historical.account_id() {
            return Err(ArtifactAuthorityIngressPrepareError::InvalidScope);
        }
        let delta =
            self.prepare_relationship_merge_validated(local, packet.from_account, historical)?;
        let evaluation = hub_viewbase::evaluate_portable_packet_artifact_authority(
            artifact,
            historical,
            delta.proposed_governance(),
            delta.expected_governance(),
        )?;
        close_ingress(
            local,
            packet.from_account,
            packet.packet_id,
            delta,
            evaluation,
        )
    }
}
