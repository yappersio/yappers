//! BIP39 account mnemonic and Hub-specific root derivation.

use std::fmt;

use bip39::{Language, Mnemonic};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::{CryptoError, EntropySource, RootSigningKey};

const DEFAULT_ENTROPY_BYTES: usize = 16;
const ROOT_HKDF_SALT: &[u8] = b"hub.account-root.v1";
const ROOT_HKDF_INFO: &[u8] = b"m/hub/1/account-root";

pub struct AccountMnemonic(Mnemonic);

impl AccountMnemonic {
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
        let mut input = Zeroizing::new([0_u8; DEFAULT_ENTROPY_BYTES]);
        entropy.fill(&mut input[..])?;
        let mnemonic = Mnemonic::from_entropy_in(Language::English, &input[..])
            .map_err(|_| CryptoError::InvalidMnemonic)?;
        Ok(Self(mnemonic))
    }

    pub fn import(phrase: &str) -> Result<Self, CryptoError> {
        let mnemonic = Mnemonic::parse_in(Language::English, phrase)
            .map_err(|_| CryptoError::InvalidMnemonic)?;
        validate_word_count(mnemonic.word_count())?;
        Ok(Self(mnemonic))
    }

    #[must_use]
    pub fn word_count(&self) -> usize {
        self.0.word_count()
    }

    /// Explicitly exposes words for backup/export UX. Returned storage wipes on drop.
    #[must_use]
    pub fn expose_words(&self) -> Zeroizing<String> {
        Zeroizing::new(self.0.to_string())
    }

    pub fn derive_root_signing_key(&self) -> Result<RootSigningKey, CryptoError> {
        let seed = Zeroizing::new(self.0.to_seed_normalized(""));
        let (mut prk, hkdf) = Hkdf::<Sha256>::extract(Some(ROOT_HKDF_SALT), &seed[..]);
        prk.as_mut_slice().zeroize();
        let mut root_seed = Zeroizing::new([0_u8; 32]);
        hkdf.expand(ROOT_HKDF_INFO, &mut root_seed[..])
            .map_err(|_| CryptoError::RootDerivationFailed)?;
        Ok(RootSigningKey::from_seed(root_seed))
    }
}

impl fmt::Debug for AccountMnemonic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccountMnemonic")
            .field("word_count", &self.word_count())
            .field("words", &"[REDACTED]")
            .finish()
    }
}

fn validate_word_count(word_count: usize) -> Result<(), CryptoError> {
    match word_count {
        12 | 24 => Ok(()),
        _ => Err(CryptoError::UnsupportedMnemonicWordCount { word_count }),
    }
}

#[cfg(test)]
mod tests {
    use hkdf::Hkdf;
    use sha2::Sha256;
    use zeroize::{Zeroize, Zeroizing};

    use super::{AccountMnemonic, ROOT_HKDF_INFO, ROOT_HKDF_SALT};
    use crate::RootSigningKey;

    #[test]
    fn account_root_domain_labels_are_exact_and_purpose_separated() {
        assert_eq!(ROOT_HKDF_SALT, b"hub.account-root.v1");
        assert_eq!(ROOT_HKDF_INFO, b"m/hub/1/account-root");
        let mnemonic = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap();
        let expected = mnemonic.derive_root_signing_key().unwrap().account_id();
        assert_ne!(
            derive_with(&mnemonic, b"hub.wrong-root.v1", ROOT_HKDF_INFO),
            expected
        );
        assert_ne!(
            derive_with(&mnemonic, ROOT_HKDF_SALT, b"m/hub/1/wrong-purpose"),
            expected
        );
    }

    fn derive_with(
        mnemonic: &AccountMnemonic,
        salt: &[u8],
        info: &[u8],
    ) -> hub_core::ids::AccountId {
        let seed = Zeroizing::new(mnemonic.0.to_seed_normalized(""));
        let (mut prk, hkdf) = Hkdf::<Sha256>::extract(Some(salt), &seed[..]);
        prk.as_mut_slice().zeroize();
        let mut root_seed = Zeroizing::new([0_u8; 32]);
        hkdf.expand(info, &mut root_seed[..]).unwrap();
        RootSigningKey::from_seed(root_seed).account_id()
    }
}
