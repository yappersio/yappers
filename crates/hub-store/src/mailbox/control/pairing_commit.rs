//! Closed atomic pairing effects use the existing authority/manifest writer.
//! Root signatures and complete evidence are prepared before this transaction.
#![deny(warnings)]

use super::*;
use crate::{GovernanceManifestCommit, GovernanceManifestCommitError};
use hub_core::{
    governance::{DeviceAuthorizedPayload, GovernanceEnvelope},
    ids::GovernanceOpId,
    mailbox::{storage_types::client_control::ClientStoreControlRow, ticket::DeviceCertificate},
    wire::GovernanceActionKind,
};
use hub_crypto::mailbox::verify_certificate;
use hub_viewbase::ValidatedManifest;

#[cfg(test)]
mod tests;

/// Whether this root ceremony appends its new operation or replays an accepted one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingCommitKind {
    /// Append exactly one new frontier-bound AUTHORIZE operation.
    Append,
    /// Check an existing operation's current frontier without appending it again.
    Existing,
}

/// Failure preserves every prior governance, mailbox and trusted-manifest row.
#[derive(Debug, thiserror::Error)]
pub enum PairingAuthorityCommitError {
    /// The closed own-account authority, signed operation or certificate disagrees.
    #[error("pairing authority commit binding differs")]
    Binding,
    /// The existing governance/manifest transaction refused its source or disk write.
    #[error(transparent)]
    Governance(#[from] GovernanceManifestCommitError),
    /// Current mailbox state, canonical data, signature, capacity or disk failure.
    #[error(transparent)]
    Mailbox(#[from] MailboxError),
}

/// Prepared same-account effects, committed with the exact governance/manifest transition.
pub struct PairingAuthorityCommitInput<'a> {
    /// Root-signed authorization whose exact payload binds this certificate.
    pub operation: &'a GovernanceEnvelope,
    /// Durable governance frontier observed before root authorization.
    pub expected_frontier: &'a [GovernanceOpId],
    /// Complete validated resulting current manifest.
    pub manifest: &'a ValidatedManifest,
    /// New append or exact accepted-operation replay.
    pub kind: PairingCommitKind,
    /// Closed complete own-account mailbox authority union.
    pub authority: PreparedAuthority,
    /// Signed roster/current-owner changes, absent before mailbox setup exists.
    pub mailbox: Option<PreparedControlImage>,
    /// Root-certified exact authorized device, retained under existing preference rules.
    pub certificate: CanonicalBytes<DeviceCertificate, 262>,
}

impl crate::Store {
    /// Commits authorization, trusted authority, preferred certificate and optional
    /// signed rosters together. Any stale source, disk or quota error rolls back
    /// every effect. This exposes no arbitrary writer hook or root secret.
    pub fn commit_pairing_authority(
        &self,
        mut input: PairingAuthorityCommitInput<'_>,
    ) -> Result<GovernanceManifestCommit, PairingAuthorityCommitError> {
        let account = input.operation.unsigned.id_body.account_id;
        let certificate = input.certificate.decode().map_err(MailboxError::from)?;
        verify_certificate(account, &certificate).map_err(MailboxError::from)?;
        let payload = decode_canonical_body::<DeviceAuthorizedPayload>(
            input.operation.unsigned.id_body.action_payload.as_slice(),
        )
        .map_err(MailboxError::from)?;
        if input.operation.unsigned.id_body.action_kind != GovernanceActionKind::AUTHORIZE
            || input.authority.local_account() != account
            || input.authority.authority().account() != account
            || input
                .authority
                .authority()
                .manifest()
                .map_err(|_| PairingAuthorityCommitError::Binding)?
                != input.manifest.manifest()
            || !input
                .authority
                .authority()
                .operations()
                .contains(input.operation)
            || input
                .mailbox
                .as_ref()
                .is_some_and(|mailbox| mailbox.state.account != account)
            || certificate.device_id != payload.device_id
            || certificate.device_generation != payload.device_generation
            || certificate.signing_key != payload.signing_public_key.into_bytes()
            || certificate.encryption_key != payload.encryption_public_key.into_bytes()
            || certificate.authorization_id
                != input.operation.unsigned.governance_op_id.into_bytes()
            || !certificate.pending
                && !input
                    .manifest
                    .manifest()
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .any(|device| {
                        device.device_id == certificate.device_id
                            && device.device_generation == certificate.device_generation
                            && device.signing_public_key.as_bytes() == &certificate.signing_key
                            && device.encryption_public_key.as_bytes()
                                == &certificate.encryption_key
                    })
        {
            return Err(PairingAuthorityCommitError::Binding);
        }
        if let Some(mailbox) = &input.mailbox {
            for exact in mailbox.state.certificates.as_slice() {
                let candidate = exact.decode().map_err(MailboxError::from)?;
                if candidate.device_id == certificate.device_id
                    && candidate.device_generation == certificate.device_generation
                    && exact != &input.certificate
                {
                    return Err(PairingAuthorityCommitError::Binding);
                }
            }
        }
        let _identity = self
            .account_backup_guard
            .lock()
            .map_err(|_| MailboxError::StateChanged)?;
        let generation = self.database_generation();
        if input.authority.database_generation() != generation
            || input
                .mailbox
                .as_ref()
                .is_some_and(|mailbox| mailbox.database_generation() != generation)
        {
            return Err(MailboxError::StateChanged.into());
        }
        let writer = self.begin_governance_manifest(
            input.operation,
            input.expected_frontier,
            input.manifest,
            input.kind == PairingCommitKind::Append,
        )?;
        apply_authority_in_write(&writer.write, &input.authority)?;
        if let Some(mailbox) = &mut input.mailbox {
            apply_control_sequence(&writer.write, std::slice::from_mut(mailbox))?;
            for exact in mailbox.state.rosters.as_slice() {
                let expected = exact.decode().map_err(MailboxError::from)?;
                let key = store_key(account, expected.store_id);
                let table = writer
                    .write
                    .open_table(schema::MAILBOX_STORE_CONTROL)
                    .map_err(MailboxError::from)?;
                let actual = table
                    .get(key.as_slice())
                    .map_err(MailboxError::from)?
                    .map(|row| decode_canonical_body::<ClientStoreControlRow>(row.value()))
                    .transpose()
                    .map_err(MailboxError::from)?;
                if actual.as_ref().is_none_or(|row| {
                    row.account != account || row.store != expected.store_id || row.roster != *exact
                }) {
                    return Err(MailboxError::StateChanged.into());
                }
            }
        }
        owner::retain_certificate_in_write(&writer.write, account, &input.certificate)?;
        writer.commit().map_err(Into::into)
    }
}
