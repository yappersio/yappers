use hub_core::{governance::RootGovernanceEnvelope, ids::GovernanceOpId};
use hub_viewbase::ValidatedManifest;

use crate::{
    GovernanceStoreError, ManifestPutOutcome, ManifestStoreError, Store, StoreError,
    governance::{append_in_write, assert_frontier_in_write},
    manifest::put_trusted_in_write,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceManifestCommit {
    pub frontier: Vec<GovernanceOpId>,
    pub manifest: ManifestPutOutcome,
}

impl Store {
    pub fn append_governance_with_manifest(
        &self,
        operation: &RootGovernanceEnvelope,
        expected_frontier: &[GovernanceOpId],
        manifest: &ValidatedManifest,
    ) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_write(&mut write)?;
        let frontier = append_in_write(&write, operation, expected_frontier)?;
        validate_manifest_frontier(operation, &frontier, manifest)?;
        let manifest_outcome = put_trusted_in_write(&write, manifest)?;
        write.commit().map_err(StoreError::from)?;
        Ok(GovernanceManifestCommit {
            frontier,
            manifest: manifest_outcome,
        })
    }

    pub fn put_manifest_at_governance_frontier(
        &self,
        expected_frontier: &[GovernanceOpId],
        manifest: &ValidatedManifest,
    ) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        let account_id = manifest.manifest().id_body.account_id;
        if manifest.manifest().id_body.governance_heads.as_slice() != expected_frontier {
            return Err(GovernanceManifestCommitError::AuthorityMismatch);
        }
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_write(&mut write)?;
        assert_frontier_in_write(&write, account_id, expected_frontier)?;
        let manifest_outcome = put_trusted_in_write(&write, manifest)?;
        write.commit().map_err(StoreError::from)?;
        Ok(GovernanceManifestCommit {
            frontier: expected_frontier.to_vec(),
            manifest: manifest_outcome,
        })
    }
}

fn configure_write(write: &mut redb::WriteTransaction) -> Result<(), StoreError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

fn validate_manifest_frontier(
    operation: &RootGovernanceEnvelope,
    frontier: &[GovernanceOpId],
    manifest: &ValidatedManifest,
) -> Result<(), GovernanceManifestCommitError> {
    let value = manifest.manifest();
    if value.id_body.account_id != operation.unsigned.id_body.account_id
        || value.id_body.governance_heads.as_slice() != frontier
    {
        return Err(GovernanceManifestCommitError::AuthorityMismatch);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum GovernanceManifestCommitError {
    #[error("governance operation and trusted manifest authority do not match")]
    AuthorityMismatch,
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
    #[error(transparent)]
    Store(#[from] StoreError),
}
