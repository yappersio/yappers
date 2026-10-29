//! Mailbox error boundary around the existing HPKE provider. No I/O. The
//! provider remains shared with pairing; mailbox callers receive mailbox errors.

use hub_core::wire::X25519PublicKey;
use zeroize::Zeroizing;

use crate::{CryptoError, EntropySource, provider};

pub(super) fn seal(
    recipient: X25519PublicKey,
    info: &[u8],
    aad: Vec<u8>,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<([u8; 32], Vec<u8>), CryptoError> {
    provider::seal_pairing_recovery_payload(recipient, info, plaintext, entropy, |_| Ok(aad))
        .map_err(|error| match error {
            CryptoError::PairingRecoveryFailed => CryptoError::MailboxSealFailed,
            error => error,
        })
}

pub(super) fn open(
    recipient: &provider::HpkeRecipientSecret,
    info: &[u8],
    encapsulated_key: &[u8; 32],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    provider::open_pairing_recovery_payload(recipient, info, encapsulated_key, ciphertext, aad)
        .map_err(|error| match error {
            CryptoError::PairingRecoveryFailed => CryptoError::MailboxOpenFailed,
            error => error,
        })
}
