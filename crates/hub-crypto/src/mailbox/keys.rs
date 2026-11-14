//! Purpose-separated root and slot keys. No I/O. MB-KEYS: full 64-byte BIP39
//! seed derives root store material; a device's own seed alone derives its slot.

use std::fmt;

use hkdf::Hkdf;
use hub_core::{
    mailbox::ids::{AllocationId, StoreId},
    wire::{Ed25519PublicKey, Ed25519Signature, X25519PublicKey},
};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::{
    CryptoError,
    provider::{HpkeRecipientSecret, SigningSecret},
};

use super::{signatures::command_transcript, tx};

/// Wiping storage for an exact mailbox signing seed during authorized local key I/O.
/// This is secret memory, with no wire representation or authority of its own.
pub type MailboxSigningSeed = Zeroizing<[u8; 32]>;

/// Per-store allocation and recovery secrets, available only to the seed holder.
pub struct MailboxRootSecrets {
    allocation: AllocationId,
    recovery_signing: MailboxSigningKey,
    recovery_encryption: MailboxRecipientKey,
}

impl MailboxRootSecrets {
    /// Derives from the complete normalized BIP39 seed, never a truncated root key.
    pub fn derive(seed: &[u8; 64], store: StoreId) -> Result<Self, CryptoError> {
        let allocation = derive(
            seed,
            b"hub.mailbox.root.v1",
            "allocation",
            &[store.as_bytes()],
        )?;
        let signing = derive(
            seed,
            b"hub.mailbox.root.v1",
            "recovery-signing",
            &[store.as_bytes()],
        )?;
        let encryption = derive(
            seed,
            b"hub.mailbox.root.v1",
            "recovery-encryption",
            &[store.as_bytes()],
        )?;
        Ok(Self {
            allocation: AllocationId::from_bytes(*allocation),
            recovery_signing: MailboxSigningKey::from_seed(signing),
            recovery_encryption: MailboxRecipientKey::from_ikm(encryption),
        })
    }

    /// Stable allocation identifier for this root and store.
    pub const fn allocation(&self) -> AllocationId {
        self.allocation
    }

    /// Recovery key proves root authority over the store's roster and signup.
    pub fn recovery_signing(&self) -> &MailboxSigningKey {
        &self.recovery_signing
    }

    /// Seed-derived HPKE key opens the account's recovery pages.
    pub fn recovery_encryption(&self) -> &MailboxRecipientKey {
        &self.recovery_encryption
    }
}

impl fmt::Debug for MailboxRootSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailboxRootSecrets")
            .field("allocation", &self.allocation)
            .field("secrets", &"[REDACTED]")
            .finish()
    }
}

/// An Ed25519 mailbox capability key; possession alone does not establish its role.
/// The validated roster, grant or service pin selects the authorized public key.
pub struct MailboxSigningKey(pub(crate) SigningSecret);

impl MailboxSigningKey {
    /// Imports the exact 32-byte seed from a validated ticket or key derivation.
    pub fn from_seed(seed: Zeroizing<[u8; 32]>) -> Self {
        Self(SigningSecret::from_seed(seed))
    }

    /// Public key for roster, grant or service authorization checks.
    pub fn public_key(&self) -> Ed25519PublicKey {
        self.0.public_key()
    }

    /// Returns a wiping copy for an explicitly authorized ticket or sync payload.
    pub fn export_seed(&self) -> Zeroizing<[u8; 32]> {
        self.0.seed_bytes()
    }

    /// Signs a session-bound command; unsigned body must omit only its own signature.
    pub fn sign_command(
        &self,
        exporter: &[u8; 32],
        request_id: &[u8; 16],
        kind: u16,
        body: &[u8],
    ) -> Result<Ed25519Signature, CryptoError> {
        Ok(self
            .0
            .sign(&command_transcript(exporter, request_id, kind, body)?))
    }
}

impl fmt::Debug for MailboxSigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MailboxSigningKey([REDACTED])")
    }
}

/// Mailbox HPKE receiver using the project's X25519/HKDF-SHA256 provider.
pub struct MailboxRecipientKey(pub(crate) HpkeRecipientSecret);

impl MailboxRecipientKey {
    /// Imports recipient IKM from the documented mailbox KDF, not raw X25519 bytes.
    pub fn from_ikm(ikm: Zeroizing<[u8; 32]>) -> Self {
        Self(HpkeRecipientSecret::from_ikm(ikm))
    }

    /// Public recipient key to put in the signed ticket or request bootstrap.
    pub fn public_key(&self) -> X25519PublicKey {
        self.0.public_key()
    }
}

impl fmt::Debug for MailboxRecipientKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MailboxRecipientKey([REDACTED])")
    }
}

/// Derives one device's store slot; account-root material cannot derive sibling slots.
pub fn derive_slot_key(
    device_seed: &[u8; 32],
    store: StoreId,
    allocation: AllocationId,
) -> Result<MailboxSigningKey, CryptoError> {
    derive(
        device_seed,
        b"hub.mailbox.slot.v1",
        "slot",
        &[store.as_bytes(), allocation.as_bytes()],
    )
    .map(MailboxSigningKey::from_seed)
}

impl crate::DeviceKeyBundle {
    /// Derives this device's slot without exposing its signing seed to application code.
    pub fn derive_mailbox_slot(
        &self,
        store: StoreId,
        allocation: AllocationId,
    ) -> Result<MailboxSigningKey, CryptoError> {
        let (signing, _encryption) = self.secret_parts();
        derive_slot_key(&signing, store, allocation)
    }
}

pub(super) fn derive(
    seed: &[u8],
    salt: &[u8],
    label: &str,
    fields: &[&[u8]],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let info = tx(label, fields)?;
    // SEC-7: `Hkdf::new` drops the extract copy; the SHA-256 cores that hold
    // the HMAC key are `ZeroizeOnDrop`.
    let hkdf = Hkdf::<Sha256>::new(Some(salt), seed);
    let mut output = Zeroizing::new([0_u8; 32]);
    hkdf.expand(&info, output.as_mut())
        .map_err(|_| CryptoError::RootDerivationFailed)?;
    Ok(output)
}
