//! Random mailbox secret and its purpose-separated expansions. No I/O. MB-KEYS:
//! only the documented fields enter each KDF; epochs use canonical Postcard.

use std::fmt;

use hub_core::{
    ids::{AccountId, DeviceId, IrohEndpointId, RoomId},
    mailbox::ids::{AllocationId, GrantId, StoreId},
};
use zeroize::Zeroizing;

use super::{MailboxRecipientKey, MailboxSigningKey, keys::derive, scalar};
use crate::{CryptoError, EntropySource};

/// Random 32-byte MRS, synced only to current devices and encrypted in recovery.
pub struct MailboxSecret(Zeroizing<[u8; 32]>);

impl MailboxSecret {
    /// Generates fresh MRS for initialization or a theft Reset.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        entropy.fill(bytes.as_mut())?;
        Ok(Self(bytes))
    }

    /// Imports MRS from an authenticated bootstrap or recovery record.
    pub fn from_bytes(bytes: Zeroizing<[u8; 32]>) -> Self {
        Self(bytes)
    }

    /// Returns a wiping copy for the authorized encrypted sync or recovery payload.
    pub fn export(&self) -> Zeroizing<[u8; 32]> {
        self.0.clone()
    }

    /// Derives the allocation's outer HPKE key at the root-signed epoch.
    pub fn outer_key(
        &self,
        store: StoreId,
        epoch: u32,
    ) -> Result<MailboxRecipientKey, CryptoError> {
        self.expand("outer", &[store.as_bytes(), &scalar(epoch)?])
            .map(MailboxRecipientKey::from_ikm)
    }

    /// Stable private registration tag for this store/contact pair.
    pub fn grant_tag(
        &self,
        store: StoreId,
        contact: AccountId,
    ) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        self.expand("grant-id", &[store.as_bytes(), contact.as_bytes()])
    }

    /// Allocation-bound ordinary contact grant identifier.
    pub fn grant_id(
        &self,
        store: StoreId,
        allocation: AllocationId,
        contact: AccountId,
    ) -> Result<GrantId, CryptoError> {
        hub_core::mailbox::allocation_binding::grant_id(
            allocation,
            &*self.grant_tag(store, contact)?,
        )
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
    }

    /// Derives the contact writer seed at its exact signed grant revision.
    pub fn grant_write_key(
        &self,
        store: StoreId,
        contact: AccountId,
        revision: u32,
    ) -> Result<MailboxSigningKey, CryptoError> {
        self.expand(
            "grant-write",
            &[store.as_bytes(), contact.as_bytes(), &scalar(revision)?],
        )
        .map(MailboxSigningKey::from_seed)
    }

    /// Stable private tag for one member device's Space wake grant at one store
    /// and waker. It names no Space publicly and never changes for the device.
    pub fn space_wake_grant_tag(
        &self,
        store: StoreId,
        room: RoomId,
        waker: IrohEndpointId,
        member_device: DeviceId,
    ) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        self.expand(
            "space-wake-grant-id",
            &[
                store.as_bytes(),
                room.as_bytes(),
                waker.as_bytes(),
                member_device.as_bytes(),
            ],
        )
    }

    /// Allocation-bound WAKE grant identifier for one member device.
    pub fn space_wake_grant_id(
        &self,
        store: StoreId,
        allocation: AllocationId,
        room: RoomId,
        waker: IrohEndpointId,
        member_device: DeviceId,
    ) -> Result<GrantId, CryptoError> {
        hub_core::mailbox::allocation_binding::grant_id(
            allocation,
            &*self.space_wake_grant_tag(store, room, waker, member_device)?,
        )
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
    }

    /// Copy identity PRF key for this store and contact.
    pub fn copy_key(
        &self,
        store: StoreId,
        contact: AccountId,
    ) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        self.expand("copy-id", &[store.as_bytes(), contact.as_bytes()])
    }

    /// Copy identity PRF key for slot-authenticated own history at this store.
    pub fn own_copy_key(&self, store: StoreId) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        self.expand("own-copy", &[store.as_bytes()])
    }

    /// First-contact HPKE key for the root-signed request epoch.
    pub fn request_key(&self, request_epoch: u32) -> Result<MailboxRecipientKey, CryptoError> {
        self.expand("request-key", &[&scalar(request_epoch)?])
            .map(MailboxRecipientKey::from_ikm)
    }

    /// First-contact copy identity PRF key for the request epoch.
    pub fn request_copy_key(&self, request_epoch: u32) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        self.expand("request-copy", &[&scalar(request_epoch)?])
    }

    /// Stable private registration tag for the store's first-contact epoch.
    pub fn request_entry_tag(
        &self,
        store: StoreId,
        request_epoch: u32,
    ) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        self.expand(
            "request-entry",
            &[store.as_bytes(), &scalar(request_epoch)?],
        )
    }

    /// Allocation-bound first-contact entry ID, separate from ordinary grants.
    pub fn request_entry(
        &self,
        store: StoreId,
        allocation: AllocationId,
        request_epoch: u32,
    ) -> Result<[u8; 16], CryptoError> {
        hub_core::mailbox::allocation_binding::request_entry_id(
            allocation,
            &*self.request_entry_tag(store, request_epoch)?,
        )
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
    }

    /// Invitation admission token for the root-signed request epoch.
    pub fn invitation(&self, request_epoch: u32) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        self.expand("invitation", &[&scalar(request_epoch)?])
    }

    /// Read capability key for account-authority records, never inbox or recovery.
    pub fn authority_read_key(
        &self,
        store: StoreId,
        authority_epoch: u32,
    ) -> Result<MailboxSigningKey, CryptoError> {
        self.expand(
            "authority-read",
            &[store.as_bytes(), &scalar(authority_epoch)?],
        )
        .map(MailboxSigningKey::from_seed)
    }

    /// XChaCha key sealing the account-authority stream at this authority epoch.
    pub fn authority_seal_key(
        &self,
        authority_epoch: u32,
    ) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        self.expand("authority-seal", &[&scalar(authority_epoch)?])
    }

    fn expand(&self, label: &str, fields: &[&[u8]]) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        derive(self.0.as_ref(), b"hub.mailbox.mrs.v1", label, fields)
    }
}

impl fmt::Debug for MailboxSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MailboxSecret([REDACTED])")
    }
}

pub(super) fn first16(bytes: &[u8]) -> Result<[u8; 16], CryptoError> {
    bytes
        .get(..16)
        .and_then(|prefix| prefix.try_into().ok())
        .ok_or(CryptoError::InvalidProtocolBody)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn tag(secret: &MailboxSecret, device: DeviceId) -> [u8; 32] {
        *secret
            .space_wake_grant_tag(
                StoreId::from_bytes([1; 16]),
                RoomId::from_bytes([2; 32]),
                IrohEndpointId::from_bytes([3; 32]),
                device,
            )
            .unwrap()
    }

    /// M4: the tag is keyed by the account secret and names the member
    /// device, so no mailbox operator can test a known Space against it.
    #[test]
    fn a_space_wake_tag_is_secret_keyed_and_device_bound() {
        let first = MailboxSecret::from_bytes(zeroize::Zeroizing::new([7; 32]));
        let second = MailboxSecret::from_bytes(zeroize::Zeroizing::new([8; 32]));
        let phone = DeviceId::from_bytes([9; 32]);
        let other = DeviceId::from_bytes([10; 32]);
        assert_ne!(tag(&first, phone), tag(&second, phone));
        assert_ne!(tag(&first, phone), tag(&first, other));
        assert_eq!(tag(&first, phone), tag(&first, phone));
        assert_ne!(
            first
                .space_wake_grant_id(
                    StoreId::from_bytes([1; 16]),
                    AllocationId::from_bytes([4; 32]),
                    RoomId::from_bytes([2; 32]),
                    IrohEndpointId::from_bytes([3; 32]),
                    phone,
                )
                .unwrap(),
            first
                .space_wake_grant_id(
                    StoreId::from_bytes([1; 16]),
                    AllocationId::from_bytes([4; 32]),
                    RoomId::from_bytes([2; 32]),
                    IrohEndpointId::from_bytes([3; 32]),
                    other,
                )
                .unwrap()
        );
    }
}
