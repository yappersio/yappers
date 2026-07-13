use hub_core::{
    codec::CanonicalWireError,
    ids::{AccountId, GovernanceOpId, ManifestId},
    manifest_refresh::{
        AssembledManifestRefreshClosure, ManifestRefreshEvidenceEntry,
        ManifestRefreshEvidenceSetHashBody, derive_manifest_refresh_envelope_digest,
        derive_manifest_refresh_evidence_set_hash, derive_manifest_refresh_route_hash,
    },
};
use hub_viewbase::{
    CompleteGovernanceError, ManifestCatalog, ManifestCatalogError, ManifestError,
    validate_complete_governance,
};

use crate::{
    GovernanceStoreError, ManifestPutOutcome, ManifestStoreError, PairingBootstrapStoreError,
    PairingWriterManifestOutcome, Store, StoreError, TransportBindingSelector,
    TransportBindingStoreError, governance::merge_closure_in_write,
    hub_card::local_route::put_refresh_route_in_write, manifest::put_trusted_in_write,
    pairing_bootstrap::advance_writer_manifest_in_write,
    transport_binding::reconcile_manifest_baselines_in_write,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SameAccountManifestAdoption {
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub governance_frontier: Vec<GovernanceOpId>,
    pub manifest: ManifestPutOutcome,
    pub writer: PairingWriterManifestOutcome,
    pub transport_conflicts: Vec<TransportBindingSelector>,
}

impl Store {
    pub fn adopt_same_account_manifest(
        &self,
        expected_writer_manifest_id: ManifestId,
        refresh: &AssembledManifestRefreshClosure,
        now_ms: u64,
    ) -> Result<SameAccountManifestAdoption, SameAccountManifestAdoptionError> {
        refresh.closure.validate_shape()?;
        let account_id = refresh.closure.responder_account;
        validate_commitments(refresh)?;
        let governance = validate_complete_governance(account_id, &refresh.envelopes)?;
        let authority = governance.authority_snapshot()?;
        let target_manifest = authority.manifest();
        if target_manifest.manifest_id != refresh.closure.target_manifest_id
            || target_manifest.id_body.governance_heads != refresh.closure.target_governance_heads
        {
            return Err(SameAccountManifestAdoptionError::AuthorityMismatch);
        }
        hub_crypto::verify_hub_card(&refresh.route_card, target_manifest)?;

        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(target_manifest, &refresh.envelopes)?;
        let validated = catalog
            .validated_manifest(target_manifest.manifest_id)
            .ok_or(SameAccountManifestAdoptionError::AuthorityMismatch)?;

        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_write(&mut write)?;
        merge_closure_in_write(
            &write,
            &refresh.envelopes,
            refresh.closure.target_governance_heads.as_slice(),
        )?;
        let manifest = put_trusted_in_write(&write, &validated)?;
        let transport_conflicts = reconcile_manifest_baselines_in_write(&write, &authority)?;
        let writer = advance_writer_manifest_in_write(
            &write,
            account_id,
            expected_writer_manifest_id,
            target_manifest,
        )?;
        put_refresh_route_in_write(&write, target_manifest, &refresh.route_card, now_ms)?;
        crate::account_view::invalidate_in_write(&write, account_id)?;
        write.commit().map_err(StoreError::from)?;

        Ok(SameAccountManifestAdoption {
            account_id,
            manifest_id: target_manifest.manifest_id,
            governance_frontier: target_manifest.id_body.governance_heads.as_slice().to_vec(),
            manifest,
            writer,
            transport_conflicts,
        })
    }
}

fn validate_commitments(
    refresh: &AssembledManifestRefreshClosure,
) -> Result<(), SameAccountManifestAdoptionError> {
    if refresh.closure.record_count != refresh.envelopes.len() as u64
        || derive_manifest_refresh_route_hash(&refresh.route_card)? != refresh.closure.route_hash
    {
        return Err(SameAccountManifestAdoptionError::CommitmentMismatch);
    }
    let entries = refresh
        .envelopes
        .iter()
        .map(|envelope| {
            Ok(ManifestRefreshEvidenceEntry {
                governance_op_id: envelope.unsigned.governance_op_id,
                envelope_digest: derive_manifest_refresh_envelope_digest(envelope)?,
            })
        })
        .collect::<Result<Vec<_>, CanonicalWireError>>()?;
    let evidence =
        ManifestRefreshEvidenceSetHashBody::new(refresh.closure.responder_account, entries)?;
    if derive_manifest_refresh_evidence_set_hash(&evidence)? != refresh.closure.evidence_set_hash {
        return Err(SameAccountManifestAdoptionError::CommitmentMismatch);
    }
    Ok(())
}

fn configure_write(write: &mut redb::WriteTransaction) -> Result<(), StoreError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum SameAccountManifestAdoptionError {
    #[error("manifest refresh authority does not match its exact governance closure")]
    AuthorityMismatch,
    #[error("manifest refresh closure commitments do not match their evidence")]
    CommitmentMismatch,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Shape(#[from] hub_core::manifest_refresh::ManifestRefreshShapeError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    CompleteGovernance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    ManifestCatalog(#[from] ManifestCatalogError),
    #[error(transparent)]
    ManifestAuthority(#[from] ManifestError),
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
    #[error(transparent)]
    TransportBinding(#[from] TransportBindingStoreError),
    #[error(transparent)]
    Pairing(#[from] PairingBootstrapStoreError),
    #[error(transparent)]
    HubCard(#[from] crate::HubCardStoreError),
    #[error(transparent)]
    Store(#[from] StoreError),
}
