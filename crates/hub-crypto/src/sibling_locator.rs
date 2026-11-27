//! A4: the account's sealed sibling locator on the mainline DHT (through pkarr records), so a
//! device restored from the recovery words alone finds a live device of its own account.
//!
//! Every key comes from the account root's restore rendezvous holder root, which no friend
//! ever receives (friends get one-way per-holder secrets and the locator seal key only), by
//! BLAKE3 key derivation under its own context:
//!
//! - **Location.** One record per day-long epoch, under the pkarr key of `seed(epoch)`. An
//!   outsider sees unrelated pkarr keys: nothing links them to the account or one epoch's record
//!   to the next. Only the root finds them again.
//! - **Encryption.** XChaCha20-Poly1305 under `seal_key`, a fresh random nonce per record,
//!   bound by its associated data to the epoch, so a record moved to another epoch does not
//!   open. Only a holder of the root writes a record that opens.
//!
//! What the record carries and when it is written is the app's
//! (`hub_app::account_restore::sibling_locator`).
use std::fmt;

use chacha20poly1305::{
    Tag, XChaCha20Poly1305, XNonce,
    aead::{AeadInOut, KeyInit},
};
use zeroize::Zeroizing;

use crate::{CryptoError, EntropySource, RestoreRendezvousSecrets};

const ROOT_CONTEXT: &str = "hub.sibling-locator.root.v1";
const LOCATION_CONTEXT: &str = "hub.sibling-locator.location.v1";
const SEAL_CONTEXT: &str = "hub.sibling-locator.seal.v1";
const AAD_DOMAIN: &[u8] = b"hub.sibling-locator.aad.v1";
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;
/// What sealing adds to a record's plaintext: the nonce and the tag.
pub const SIBLING_LOCATOR_SEAL_OVERHEAD: usize = NONCE_BYTES + TAG_BYTES;
/// How long one record location stands: a day.
pub const SIBLING_LOCATOR_EPOCH_MS: u64 = 24 * 60 * 60 * 1000;

/// The epoch `now_ms` falls in.
#[must_use]
pub const fn sibling_locator_epoch(now_ms: u64) -> u64 {
    now_ms / SIBLING_LOCATOR_EPOCH_MS
}

/// The account's sibling locator keys (see the module doc). `Debug` hides them.
#[derive(Clone)]
pub struct SiblingLocatorKeys {
    root: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for SiblingLocatorKeys {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SiblingLocatorKeys([REDACTED])")
    }
}

impl RestoreRendezvousSecrets {
    /// The account's sibling locator keys, derived from the holder root no friend holds.
    #[must_use]
    pub fn sibling_locator_keys(&self) -> SiblingLocatorKeys {
        SiblingLocatorKeys {
            root: Zeroizing::new(blake3::derive_key(ROOT_CONTEXT, &self.holder_root[..])),
        }
    }
}

fn aad(epoch: u64) -> Vec<u8> {
    let mut aad = AAD_DOMAIN.to_vec();
    aad.extend_from_slice(&epoch.to_be_bytes());
    aad
}

impl SiblingLocatorKeys {
    fn derive(&self, context: &str, input: &[u8]) -> Zeroizing<[u8; 32]> {
        let mut material = Zeroizing::new(Vec::with_capacity(32 + input.len()));
        material.extend_from_slice(&self.root[..]);
        material.extend_from_slice(input);
        Zeroizing::new(blake3::derive_key(context, &material))
    }

    /// The pkarr signing seed the record of `epoch` lives under.
    #[must_use]
    pub fn seed(&self, epoch: u64) -> Zeroizing<[u8; 32]> {
        self.derive(LOCATION_CONTEXT, &epoch.to_be_bytes())
    }

    /// `plaintext` sealed as the record of `epoch`.
    pub fn seal(
        &self,
        epoch: u64,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
    ) -> Result<Vec<u8>, CryptoError> {
        let mut nonce = [0_u8; NONCE_BYTES];
        entropy.fill(&mut nonce)?;
        let key = self.derive(SEAL_CONTEXT, &[]);
        let mut sealed = plaintext.to_vec();
        let tag = XChaCha20Poly1305::new_from_slice(&key[..])
            .map_err(|_| CryptoError::EncryptionKeyConstructionFailed)?
            .encrypt_inout_detached(&XNonce::from(nonce), &aad(epoch), (&mut sealed[..]).into())
            .map_err(|_| CryptoError::PayloadEncryptionFailed)?;
        let mut out = Vec::with_capacity(SIBLING_LOCATOR_SEAL_OVERHEAD + sealed.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        out.extend_from_slice(tag.as_ref());
        Ok(out)
    }

    /// The plaintext `sealed` carries as the record of `epoch`; refused when it was sealed for
    /// another epoch or by another account.
    pub fn open(&self, epoch: u64, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
        if sealed.len() < SIBLING_LOCATOR_SEAL_OVERHEAD {
            return Err(CryptoError::PayloadDecryptionFailed);
        }
        let (nonce, rest) = sealed.split_at(NONCE_BYTES);
        let (ciphertext, tag) = rest.split_at(rest.len() - TAG_BYTES);
        let nonce: [u8; NONCE_BYTES] = nonce
            .try_into()
            .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
        let tag: [u8; TAG_BYTES] = tag
            .try_into()
            .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
        let key = self.derive(SEAL_CONTEXT, &[]);
        let mut plaintext = Zeroizing::new(ciphertext.to_vec());
        XChaCha20Poly1305::new_from_slice(&key[..])
            .map_err(|_| CryptoError::EncryptionKeyConstructionFailed)?
            .decrypt_inout_detached(
                &XNonce::from(nonce),
                &aad(epoch),
                (&mut plaintext[..]).into(),
                &Tag::from(tag),
            )
            .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
        Ok(plaintext)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::{AccountMnemonic, OsEntropy};

    fn keys(words: &str) -> SiblingLocatorKeys {
        AccountMnemonic::import(words)
            .unwrap()
            .derive_restore_rendezvous()
            .unwrap()
            .sibling_locator_keys()
    }

    const A: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const B: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";

    /// Two accounts and two epochs never share a location; the same root finds its own again;
    /// a record opens only in its own epoch and account.
    #[test]
    fn locations_are_unlinkable_and_records_open_only_in_place() {
        let (a, again, b) = (keys(A), keys(A), keys(B));
        assert_eq!(*a.seed(7), *again.seed(7));
        assert_ne!(*a.seed(7), *b.seed(7));
        assert_ne!(*a.seed(7), *a.seed(8));
        let sealed = a.seal(7, b"sibling", &mut OsEntropy).unwrap();
        assert_eq!(&*again.open(7, &sealed).unwrap(), b"sibling");
        assert!(a.open(8, &sealed).is_err());
        assert!(b.open(7, &sealed).is_err());
    }
}
