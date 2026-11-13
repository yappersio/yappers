//! Owner-slot setup distinguishes finalized accounts from an installed activated pairing.
//! The latter never publishes a global identity marker or enables the history writer.
#![deny(warnings)]
use super::*;
use hub_core::{
    governance::{DeviceActivatedPayload, GovernanceSigner},
    ids::PairingSessionId,
    pairing_bootstrap::{PairingBootstrapHash, derive_pairing_bootstrap_hash},
    wire::PairingTranscriptDigest,
};

/// Private local credential source, rechecked under the account identity guard.
pub(super) enum LocalSlotSource {
    /// Existing finalized identity; ordinary receive and lifecycle checks remain required.
    Ready(crate::LocalIdentity),
    /// Exact durable pending pairing, usable only with its accepted activation.
    Pairing {
        /// Exact journal, vault and installed bootstrap commitments.
        snapshot: PairingSnapshot,
        /// Accepted self-activation rechecked against the durable own-authority index.
        activation: CanonicalBytes<GovernanceEnvelope, 2048>,
    },
}
/// Public commitments only; no root key, vault plaintext or generic signing capability.
#[derive(PartialEq, Eq)]
pub(super) struct PairingSnapshot {
    session: PairingSessionId,
    transcript: PairingTranscriptDigest,
    proposal: [u8; 32],
    vault: [u8; 32],
    bootstrap: PairingBootstrapHash,
}
impl LocalSlotSource {
    /// Captures a bound installed pairing while the caller holds the identity guard.
    pub(super) fn pairing(
        store: &crate::Store,
        account: AccountId,
        device: &DeviceKeyBundle,
        activation: &CanonicalBytes<GovernanceEnvelope, 2048>,
    ) -> MailboxResult<Self> {
        Ok(Self::Pairing {
            snapshot: capture(store, account, device, activation)?,
            activation: activation.clone(),
        })
    }
    /// Ordinary finalized-account setup retains the existing receive witness check.
    pub(super) fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }
    /// Called under the identity guard before any exporter-bound proof is released.
    pub(super) fn recheck(
        &self,
        store: &crate::Store,
        account: AccountId,
        device: &DeviceKeyBundle,
    ) -> MailboxResult<()> {
        match self {
            Self::Ready(identity) => {
                if crate::identity_init::current_identity_marker(store)? != Some(*identity) {
                    return Err(MailboxError::StateChanged);
                }
            }
            Self::Pairing {
                snapshot,
                activation,
            } => {
                if *snapshot != capture(store, account, device, activation)? {
                    return Err(MailboxError::StateChanged);
                }
            }
        }
        Ok(())
    }
}
fn capture(
    store: &crate::Store,
    account: AccountId,
    device: &DeviceKeyBundle,
    activation: &CanonicalBytes<GovernanceEnvelope, 2048>,
) -> MailboxResult<PairingSnapshot> {
    if crate::identity_init::current_identity_marker(store)?.is_some() {
        return Err(MailboxError::StateChanged);
    }
    let paired = store
        .pending_paired_identity()?
        .ok_or(MailboxError::PendingAuthority)?;
    crate::identity_init::pairing_attempt::require_bound(store, &paired)?;
    if !store.vault().contains_exact(paired.device_vault())? {
        return Err(MailboxError::StateChanged);
    }
    if paired.account_id() != account
        || paired.device_id() != device.device_id()
        || paired.device_generation() != device.generation()
        || paired.signing_public_key() != device.signing_key().public_key()
        || paired.encryption_public_key() != device.encryption_key().public_key()
    {
        return Err(MailboxError::StateChanged);
    }
    let installed = store
        .pairing_bootstraps()
        .get(account)
        .map_err(bootstrap_error)?
        .ok_or(MailboxError::PendingAuthority)?;
    if !installed.stage.is_catching_up()
        || installed.ready.is_some()
        || installed.bundle.session_id != paired.transcript().offer.session_id
        || installed.bundle.transcript_digest != paired.transcript_digest()
    {
        return Err(MailboxError::StateChanged);
    }
    installed
        .bundle
        .validate_for_transcript(paired.transcript())
        .map_err(|_| MailboxError::InvalidInput("paired slot bootstrap binding"))?;
    let operation = activation.decode()?;
    let payload = decode_canonical_body::<DeviceActivatedPayload>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )?;
    let bootstrap = derive_pairing_bootstrap_hash(&installed.bundle)?;
    if !operation
        .unsigned
        .id_body
        .is_known_action(hub_core::wire::GovernanceActionKind::DEVICE_ACTIVATED)
        || operation.unsigned.id_body.account_id != account
        || payload.account_id != account
        || payload.device_id != device.device_id()
        || payload.device_generation != device.generation()
        || payload.authorization_op_id != installed.bundle.authorization_operation_id
        || payload.bootstrap_hash != bootstrap
        || !matches!(operation.signer,GovernanceSigner::Device { signing_public_key } if signing_public_key==device.signing_key().public_key())
    {
        return Err(MailboxError::StateChanged);
    }
    hub_crypto::verify_governance_operation_crypto(account, &operation)?;
    let current = store
        .mailbox()
        .control_authority_snapshot(account, account, device.device_id(), device.generation())?
        .ok_or(MailboxError::PendingAuthority)?;
    let entry = current
        .current_device()
        .ok_or(MailboxError::PendingAuthority)?;
    if !current.active()
        || current.known_revoked()
        || entry.signing_public_key != paired.signing_public_key()
        || entry.encryption_public_key != paired.encryption_public_key()
        || entry.iroh_endpoint_id != paired.iroh_endpoint_id()
    {
        return Err(MailboxError::StateChanged);
    }
    let read = store.database().begin_read()?;
    let table = read.open_table(schema::MAILBOX_AUTHORITIES)?;
    let key = [
        prefix(1, account, account).as_slice(),
        operation.unsigned.governance_op_id.as_bytes(),
    ]
    .concat();
    if table.get(key.as_slice())?.as_ref().map(|row| row.value()) != Some(activation.as_bytes()) {
        return Err(MailboxError::PendingAuthority);
    }
    Ok(PairingSnapshot {
        session: paired.transcript().offer.session_id,
        transcript: paired.transcript_digest(),
        proposal: *blake3::hash(&encode_canonical_body(paired.proposal())?).as_bytes(),
        vault: *blake3::hash(
            &paired
                .device_vault()
                .encode()
                .map_err(crate::StoreError::VaultCodec)?,
        )
        .as_bytes(),
        bootstrap,
    })
}
fn bootstrap_error(error: crate::PairingBootstrapStoreError) -> MailboxError {
    match error {
        crate::PairingBootstrapStoreError::Store(error) => MailboxError::from(error),
        crate::PairingBootstrapStoreError::Corrupt(reason) => MailboxError::Integrity(reason),
        _ => MailboxError::InvalidInput("paired slot bootstrap source"),
    }
}
