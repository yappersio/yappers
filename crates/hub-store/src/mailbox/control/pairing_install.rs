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
        mailbox: Option<PreparedControlImage>,
    ) -> MailboxResult<()> {
        self.install_mailbox_with_updates(authority, mailbox, &[])
    }

    /// Installs the verified root choice and its per-friend jobs atomically.
    pub fn install_mailbox_with_updates(
        &self,
        authority: PreparedAuthority,
        mut mailbox: Option<PreparedControlImage>,
        jobs: &[hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate],
    ) -> MailboxResult<()> {
        if !jobs.is_empty()
            && mailbox.as_ref().is_none_or(|image| {
                jobs.iter().any(|job| {
                    job.account != image.state.account
                        || job.generation != image.state.authority_epoch
                })
            })
        {
            return Err(MailboxError::StateChanged);
        }
        if !jobs.is_empty() {
            let identity = self
                .local_identity()?
                .ok_or(MailboxError::PendingAuthority)?;
            if identity.kind() != crate::LocalIdentityKind::Root {
                return Err(MailboxError::InvalidInput(
                    "mailbox switch requires main device",
                ));
            }
            let image = mailbox.as_ref().ok_or(MailboxError::PendingAuthority)?;
            for route in image.state.own_authority.decode()?.routes.as_slice() {
                let store = route.decode()?.store.decode()?.store_id;
                let check = self
                    .mailbox()
                    .mailbox_check(identity.account_id(), store)?
                    .ok_or(MailboxError::PendingAuthority)?;
                if !check.confirmed
                    || !check.final_verification
                    || check.passed != 63
                    || check.cleanup_pending
                    || check.source_generation.checked_add(1) != Some(image.state.authority_epoch)
                {
                    return Err(MailboxError::InvalidInput(
                        "checked typed mailbox confirmation required",
                    ));
                }
            }
        }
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
        crate::mailbox::switching::queue_updates(&tx, jobs)?;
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
        if !activation
            .unsigned
            .id_body
            .is_known_action(GovernanceActionKind::DEVICE_ACTIVATED)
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
