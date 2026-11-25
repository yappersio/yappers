//! BIP39 account mnemonic and Hub-specific root derivation.

use std::fmt;

use bip39::{Language, Mnemonic};
use hkdf::Hkdf;
use hub_core::{ids::RecoveryTopicId, wire::RecoveryCapability};
use sha2::Sha256;
use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::{CryptoError, EntropySource, RootSigningKey};

const DEFAULT_ENTROPY_BYTES: usize = 16;
const ROOT_HKDF_SALT: &[u8] = b"hub.account-root.v1";
const ROOT_HKDF_INFO: &[u8] = b"m/hub/1/account-root";
const RECOVERY_HKDF_SALT: &[u8] = b"hub.account-recovery.v1";
const RECOVERY_CAPABILITY_HKDF_INFO: &[u8] = b"m/hub/1/recovery-capability";
const RECOVERY_TOPIC_HKDF_INFO: &[u8] = b"m/hub/1/recovery-topic";
// Proposed v1 allocations for Root review; unrelated to recovery capabilities.
const ACCOUNT_BACKUP_HKDF_SALT: &[u8] = b"hub.account-backup.v1";
const ACCOUNT_BACKUP_HKDF_INFO: &[u8] = b"m/hub/1/account-backup-encryption";
/// Reserved before the tag (B4, 2026-11-23): the future mini app wallet derives
/// from this salt. Nothing uses it in 0.0.2.
#[allow(dead_code, reason = "reserved before the tag; no wallet exists yet")]
pub const MINIAPP_WALLET_HKDF_SALT: &[u8] = b"hub.miniapp-wallet.v1";

#[derive(Clone, PartialEq, Eq)]
pub struct AccountRecoveryMaterial {
    capability: RecoveryCapability,
    topic_id: RecoveryTopicId,
}

impl AccountRecoveryMaterial {
    pub(crate) fn from_parts(capability: RecoveryCapability, topic_id: RecoveryTopicId) -> Self {
        Self {
            capability,
            topic_id,
        }
    }

    #[must_use]
    pub fn capability(&self) -> RecoveryCapability {
        self.capability.clone()
    }

    #[must_use]
    pub const fn topic_id(&self) -> RecoveryTopicId {
        self.topic_id
    }
}

impl fmt::Debug for AccountRecoveryMaterial {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccountRecoveryMaterial")
            .field("capability", &"[REDACTED]")
            .field("topic_id", &self.topic_id)
            .finish()
    }
}

pub struct AccountMnemonic(Mnemonic);

// The bip39 feature "zeroize" gives Mnemonic a zeroizing Drop; it is the only field.
impl ZeroizeOnDrop for AccountMnemonic {}

// The real field type: if bip39's zeroize feature went away, this would not compile.
const _: fn() = || {
    fn zeroizes_on_drop<T: ZeroizeOnDrop>() {}
    zeroizes_on_drop::<Mnemonic>();
};

impl AccountMnemonic {
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
        let mut input = Zeroizing::new([0_u8; DEFAULT_ENTROPY_BYTES]);
        entropy.fill(&mut input[..])?;
        let mnemonic = Mnemonic::from_entropy_in(Language::English, &input[..])
            .map_err(|_| CryptoError::InvalidMnemonic)?;
        Ok(Self(mnemonic))
    }

    /// Reads recovery words as people type them: case, repeated spaces, tabs and surrounding
    /// newlines do not change the phrase. What counts as a word does not change.
    ///
    /// HUNT-recovery-2: a Turkish keyboard types `İ` (U+0130) for a capital `i`, a Turkish
    /// lowercasing turns `I` into `ı` (U+0131), and an English lowercasing turns `İ` into `i`
    /// plus a combining dot (U+0307). Every BIP39 English word is ASCII, so each of these can
    /// only mean `i`; folding them never makes a wrong phrase valid.
    pub fn import(phrase: &str) -> Result<Self, CryptoError> {
        // One wrapped buffer, never grown past the phrase's length (every fold is shorter):
        // every intermediate holding the phrase is wiped on drop.
        let mut normalized = Zeroizing::new(String::with_capacity(phrase.len()));
        for word in phrase.split_whitespace() {
            if !normalized.is_empty() {
                normalized.push(' ');
            }
            for character in word.chars() {
                match character {
                    '\u{130}' | '\u{131}' => normalized.push('i'),
                    '\u{307}' if normalized.ends_with('i') => {}
                    other => normalized.push(other.to_ascii_lowercase()),
                }
            }
        }
        let mnemonic = Mnemonic::parse_in(Language::English, normalized.as_str())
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
        root_from_seed(&seed[..])
    }

    /// Derives mailbox allocation/recovery keys from the complete normalized BIP39 seed.
    pub fn derive_mailbox_root(
        &self,
        store: hub_core::mailbox::ids::StoreId,
    ) -> Result<crate::mailbox::MailboxRootSecrets, CryptoError> {
        let seed = Zeroizing::new(self.0.to_seed_normalized(""));
        crate::mailbox::MailboxRootSecrets::derive(&seed, store)
    }

    /// Purpose-separated account-export key. Never exported outside Crypto.
    pub(crate) fn derive_account_backup_key(&self) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        let seed = Zeroizing::new(self.0.to_seed_normalized(""));
        // SEC-7: `Hkdf::new` drops the extract copy instead of returning it;
        // the SHA-256 cores that hold the HMAC key are `ZeroizeOnDrop`
        // (sha2's zeroize feature).
        let hkdf = Hkdf::<Sha256>::new(Some(ACCOUNT_BACKUP_HKDF_SALT), &seed[..]);
        let mut key = Zeroizing::new([0_u8; 32]);
        hkdf.expand(ACCOUNT_BACKUP_HKDF_INFO, &mut key[..])
            .map_err(|_| CryptoError::RootDerivationFailed)?;
        Ok(key)
    }
    /// Purpose-separated restore rendezvous secrets of the account these words derive
    /// (`crate::restore_rendezvous`).
    pub fn derive_restore_rendezvous(
        &self,
    ) -> Result<crate::RestoreRendezvousSecrets, CryptoError> {
        let seed = Zeroizing::new(self.0.to_seed_normalized(""));
        let account = root_from_seed(&seed[..])?.account_id();
        crate::RestoreRendezvousSecrets::derive(&seed[..], account)
    }

    pub fn derive_recovery_material(&self) -> Result<AccountRecoveryMaterial, CryptoError> {
        let seed = Zeroizing::new(self.0.to_seed_normalized(""));
        // SEC-7: see `derive_account_backup_key`.
        let hkdf = Hkdf::<Sha256>::new(Some(RECOVERY_HKDF_SALT), &seed[..]);

        let mut capability = Zeroizing::new([0_u8; RecoveryCapability::BYTE_LEN]);
        hkdf.expand(RECOVERY_CAPABILITY_HKDF_INFO, &mut capability[..])
            .map_err(|_| CryptoError::RootDerivationFailed)?;
        let mut topic_id = [0_u8; RecoveryTopicId::BYTE_LEN];
        hkdf.expand(RECOVERY_TOPIC_HKDF_INFO, &mut topic_id)
            .map_err(|_| CryptoError::RootDerivationFailed)?;

        Ok(AccountRecoveryMaterial {
            capability: RecoveryCapability::from_bytes(*capability),
            topic_id: RecoveryTopicId::from_bytes(topic_id),
        })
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

fn root_from_seed(seed: &[u8]) -> Result<RootSigningKey, CryptoError> {
    // SEC-7: `Hkdf::new` drops the extract copy instead of returning it; the
    // SHA-256 cores that hold the HMAC key are `ZeroizeOnDrop`.
    let hkdf = Hkdf::<Sha256>::new(Some(ROOT_HKDF_SALT), seed);
    let mut root_seed = Zeroizing::new([0_u8; 32]);
    hkdf.expand(ROOT_HKDF_INFO, &mut root_seed[..])
        .map_err(|_| CryptoError::RootDerivationFailed)?;
    Ok(RootSigningKey::from_seed(root_seed))
}

fn validate_word_count(word_count: usize) -> Result<(), CryptoError> {
    match word_count {
        12 | 24 => Ok(()),
        _ => Err(CryptoError::UnsupportedMnemonicWordCount { word_count }),
    }
}

#[cfg(test)]
mod tests {
    use data_encoding::HEXLOWER;
    use hkdf::Hkdf;
    use sha2::Sha256;
    use zeroize::{Zeroize, Zeroizing};

    use super::{
        AccountMnemonic, RECOVERY_CAPABILITY_HKDF_INFO, RECOVERY_HKDF_SALT,
        RECOVERY_TOPIC_HKDF_INFO, ROOT_HKDF_INFO, ROOT_HKDF_SALT,
    };
    use crate::RootSigningKey;

    /// SEC-7: the SHA-256 state behind every `Hkdf` wipes its key when it
    /// drops, from sha2's `zeroize` feature.
    #[test]
    fn the_hkdf_hash_state_is_zeroize_on_drop() {
        fn assert_zeroized<T: zeroize::ZeroizeOnDrop>() {}
        assert_zeroized::<Sha256>();
    }

    /// HUNT-recovery-2: words typed on a Turkish keyboard (`İ`, `ı`) or lowercased in English
    /// from one (`i` + U+0307) are the same phrase; a dot on any other letter, or a word that
    /// is wrong after folding, is still refused.
    #[test]
    fn turkish_i_forms_fold_to_the_same_phrase() {
        const PHRASE: &str =
            "legal winner thank year wave sausage worth useful legal winner thank yellow";
        let expected = AccountMnemonic::import(PHRASE)
            .unwrap()
            .derive_root_signing_key()
            .unwrap()
            .account_id();
        for typed in [
            PHRASE.to_ascii_uppercase().replace('I', "\u{130}"),
            PHRASE.replace('i', "\u{131}"),
            PHRASE.replace('i', "i\u{307}"),
        ] {
            let imported = AccountMnemonic::import(&typed).unwrap();
            assert_eq!(
                imported.derive_root_signing_key().unwrap().account_id(),
                expected
            );
        }
        assert!(AccountMnemonic::import(&PHRASE.replace("legal", "le\u{307}gal")).is_err());
        assert!(AccountMnemonic::import(&PHRASE.replace("winner", "w\u{131}\u{131}nner")).is_err());
    }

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

    #[test]
    fn account_recovery_domain_labels_are_exact_and_purpose_separated() {
        assert_eq!(RECOVERY_HKDF_SALT, b"hub.account-recovery.v1");
        assert_eq!(
            RECOVERY_CAPABILITY_HKDF_INFO,
            b"m/hub/1/recovery-capability"
        );
        assert_eq!(RECOVERY_TOPIC_HKDF_INFO, b"m/hub/1/recovery-topic");

        let mnemonic = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap();
        let material = mnemonic.derive_recovery_material().unwrap();
        assert_ne!(
            material.capability().as_bytes(),
            material.topic_id().as_bytes()
        );

        assert_eq!(
            HEXLOWER.encode(material.capability().as_bytes()),
            "09a3f633c0b2b623713adb66e23e5ba4d5c387461644b6916a3f854873a2fb89"
        );
        assert_eq!(
            HEXLOWER.encode(material.topic_id().as_bytes()),
            "7cf70a5a1b2c0b282293cdce611ca31b5ddb10ae3049a12e568ea41d2ffb16c1"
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
