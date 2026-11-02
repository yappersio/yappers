//! The existing authority writer also admits closed same-transaction pairing effects.
use super::*;

/// Uncommitted existing authority transition; dropping it rolls back every effect.
pub(crate) struct AuthorityWrite {
    /// Writer retained for closed same-transaction effects inside this crate.
    pub(crate) write: redb::WriteTransaction,
    result: GovernanceManifestCommit,
}
impl AuthorityWrite {
    /// Performs the single durable commit after every closed effect succeeded.
    pub(crate) fn commit(self) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        self.write.commit()?;
        Ok(self.result)
    }
}

impl Store {
    /// Prepares the existing complete-closure merge for closed atomic account effects.
    pub(crate) fn begin_merge_governance_manifest(
        &self,
        operations: &[GovernanceEnvelope],
        manifest: &ValidatedManifest,
    ) -> Result<AuthorityWrite, GovernanceManifestCommitError> {
        let value = manifest.manifest();
        if operations.first().map(|op| op.unsigned.id_body.account_id)
            != Some(value.id_body.account_id)
        {
            return Err(GovernanceManifestCommitError::AuthorityMismatch);
        }
        let frontier = value.id_body.governance_heads.as_slice();
        let read = self.database().begin_read()?;
        let prepared_manifest = prepare_trusted_in_read(&read, manifest)?;
        let prepared_writer = prepare_governance_writer_manifest_transition_in_read(&read, value)?;
        drop(read);
        let write = crate::durable_write(&self.database())?;
        let checked_writer =
            check_prepared_writer_manifest_transition_in_write(&write, &prepared_writer)?;
        merge_closure_in_write(&write, operations, frontier)?;
        let outcome = apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        apply_checked_writer_manifest_transition_in_write(checked_writer)?;
        Ok(AuthorityWrite {
            write,
            result: GovernanceManifestCommit {
                frontier: frontier.to_vec(),
                manifest: outcome,
            },
        })
    }

    /// Prepares the house authority transition without committing or exposing it publicly.
    pub(crate) fn begin_governance_manifest(
        &self,
        operation: &GovernanceEnvelope,
        expected_frontier: &[GovernanceOpId],
        manifest: &ValidatedManifest,
        append: bool,
    ) -> Result<AuthorityWrite, GovernanceManifestCommitError> {
        let read = self.database().begin_read()?;
        let prepared_manifest = prepare_trusted_in_read(&read, manifest)?;
        let prepared_writer =
            prepare_governance_writer_manifest_transition_in_read(&read, manifest.manifest())?;
        drop(read);
        let write = crate::durable_write(&self.database())?;
        let checked_writer =
            check_prepared_writer_manifest_transition_in_write(&write, &prepared_writer)?;
        let frontier = if append {
            append_in_write(&write, operation, expected_frontier)?
        } else {
            assert_frontier_in_write(
                &write,
                operation.unsigned.id_body.account_id,
                expected_frontier,
            )?;
            expected_frontier.to_vec()
        };
        validate_manifest_frontier(operation, &frontier, manifest)?;
        let manifest_outcome = apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        apply_checked_writer_manifest_transition_in_write(checked_writer)?;
        Ok(AuthorityWrite {
            write,
            result: GovernanceManifestCommit {
                frontier,
                manifest: manifest_outcome,
            },
        })
    }
}
