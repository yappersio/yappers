//! Local identity and current device authority are checked again inside the receive commit.

use super::super::{MailboxError, MailboxRepository, MailboxResult};
use hub_core::ids::AccountId;
use hub_crypto::DeviceKeyBundle;

pub(crate) struct LocalReceiveWitness {
    pub(crate) identity: crate::LocalIdentity,
    generation: u64,
    authority: [u8; 32],
}

impl MailboxRepository<'_> {
    /// Checks that the exact installed device still has current own-account authority.
    /// This foreground check exports no receive/commit capability or signing key.
    pub fn check_current_device(
        &self,
        account: AccountId,
        device: &DeviceKeyBundle,
    ) -> MailboxResult<()> {
        self.local_receive_witness(account, device).map(|_| ())
    }

    pub(crate) fn local_receive_witness(
        &self,
        account: AccountId,
        device: &DeviceKeyBundle,
    ) -> MailboxResult<LocalReceiveWitness> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let generation = self.store.database_generation();
        let identity = crate::identity_init::current_identity_marker(self.store)?
            .ok_or(MailboxError::PendingAuthority)?;
        if identity.account_id() != account
            || identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
        {
            return Err(MailboxError::StateChanged);
        }
        let current = self
            .control_authority_snapshot(account, account, device.device_id(), device.generation())?
            .ok_or(MailboxError::PendingAuthority)?;
        let entry = current
            .current_device()
            .ok_or(MailboxError::PendingAuthority)?;
        if !current.active()
            || current.known_revoked()
            || entry.signing_public_key != device.signing_key().public_key()
            || entry.encryption_public_key != device.encryption_key().public_key()
            || entry.iroh_endpoint_id != identity.iroh_endpoint_id()
        {
            return Err(MailboxError::StateChanged);
        }
        Ok(LocalReceiveWitness {
            identity,
            generation,
            authority: current.fingerprint(),
        })
    }
}

impl LocalReceiveWitness {
    pub(crate) fn check(
        &self,
        store: &crate::Store,
        generation: u64,
        write: &redb::WriteTransaction,
    ) -> MailboxResult<()> {
        if generation != self.generation
            || crate::identity_init::current_identity_marker(store)? != Some(self.identity)
        {
            return Err(MailboxError::StateChanged);
        }
        super::super::control::check_control_authority_in_write(
            write,
            self.identity.account_id(),
            self.identity.account_id(),
            Some(self.authority),
        )
    }
}
