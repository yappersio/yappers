//! Durable pairing installation and root-free activation share the house authority writer.
//! Closed prepared effects keep live governance and mailbox point indexes coherent.
#![deny(warnings)]

use super::*;
use crate::GovernanceManifestCommit;
use hub_core::{governance::GovernanceEnvelope, ids::GovernanceOpId, wire::GovernanceActionKind};
use hub_viewbase::ValidatedManifest;

impl crate::Store {
    /// Installs verified bootstrap credentials only at their durable live authority frontier.
    /// A changed source aborts both the authority cache and the optional owner image.
    pub fn install_pairing_mailbox(
        &self,
        authority: PreparedAuthority,
        mut mailbox: Option<PreparedControlImage>,
    ) -> MailboxResult<()> {
        let _identity = self
            .account_backup_guard
            .lock()
            .map_err(|_| MailboxError::StateChanged)?;
        check(self, &authority, mailbox.as_ref())?;
        let tx = crate::durable_write(&self.database())?;
        crate::governance::assert_frontier_in_write(
            &tx,
            authority.local_account(),
            authority.authority().governance_heads(),
        )
        .map_err(|error| match error {
            crate::GovernanceStoreError::FrontierConflict { .. } => MailboxError::StateChanged,
            error => MailboxError::from(error),
        })?;
        apply_authority_in_write(&tx, &authority)?;
        if let Some(mailbox) = &mut mailbox {
            apply_control_sequence(&tx, std::slice::from_mut(mailbox))?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Appends a device activation with its validated manifest and own authority indexes.
    /// This permits no root authorization and signs nothing inside the writer.
    pub fn commit_pairing_activation(
        &self,
        activation: &GovernanceEnvelope,
        frontier: &[GovernanceOpId],
        manifest: &ValidatedManifest,
        authority: PreparedAuthority,
    ) -> Result<GovernanceManifestCommit, PairingAuthorityCommitError> {
        if activation.unsigned.id_body.action_kind != GovernanceActionKind::DEVICE_ACTIVATED
            || !authority.authority().operations().contains(activation)
        {
            return Err(PairingAuthorityCommitError::Binding);
        }
        check_manifest(&authority, manifest)?;
        let _identity = self
            .account_backup_guard
            .lock()
            .map_err(|_| MailboxError::StateChanged)?;
        check(self, &authority, None)?;
        let writer = self.begin_governance_manifest(activation, frontier, manifest, true)?;
        apply_authority_in_write(&writer.write, &authority)?;
        writer.commit().map_err(Into::into)
    }

    /// Adopts a complete recovered live closure and its own mailbox indexes atomically.
    pub fn merge_pairing_governance(
        &self,
        manifest: &ValidatedManifest,
        authority: PreparedAuthority,
    ) -> Result<GovernanceManifestCommit, PairingAuthorityCommitError> {
        check_manifest(&authority, manifest)?;
        let _identity = self
            .account_backup_guard
            .lock()
            .map_err(|_| MailboxError::StateChanged)?;
        check(self, &authority, None)?;
        let writer =
            self.begin_merge_governance_manifest(authority.authority().operations(), manifest)?;
        apply_authority_in_write(&writer.write, &authority)?;
        writer.commit().map_err(Into::into)
    }
}

fn check(
    store: &crate::Store,
    authority: &PreparedAuthority,
    mailbox: Option<&PreparedControlImage>,
) -> MailboxResult<()> {
    if authority.local_account() != authority.authority().account()
        || authority.database_generation() != store.database_generation()
        || mailbox.is_some_and(|image| {
            image.state.account != authority.local_account()
                || image.database_generation() != store.database_generation()
        })
    {
        return Err(MailboxError::StateChanged);
    }
    Ok(())
}

fn check_manifest(
    authority: &PreparedAuthority,
    manifest: &ValidatedManifest,
) -> Result<(), PairingAuthorityCommitError> {
    if authority
        .authority()
        .manifest()
        .map_err(|_| PairingAuthorityCommitError::Binding)?
        != manifest.manifest()
    {
        return Err(PairingAuthorityCommitError::Binding);
    }
    Ok(())
}
