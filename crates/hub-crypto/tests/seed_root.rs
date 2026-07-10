use hub_core::ids::AccountId;
use hub_crypto::{AccountMnemonic, CryptoError, EntropyError, EntropySource};

const ACCOUNT_VECTOR: &str =
    include_str!("../../../testdata/crypto-v1/hub-account-zero-entropy.txt");

struct FixedEntropy {
    bytes: Vec<u8>,
    cursor: usize,
}

impl FixedEntropy {
    fn new(bytes: Vec<u8>) -> Self {
        Self { bytes, cursor: 0 }
    }
}

impl EntropySource for FixedEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        let end = self.cursor + destination.len();
        destination.copy_from_slice(&self.bytes[self.cursor..end]);
        self.cursor = end;
        Ok(())
    }
}

#[test]
fn default_generation_is_twelve_words_and_matches_bip39_vector() {
    let entropy_bytes = decode_hex_field("entropy");
    let mut entropy = FixedEntropy::new(entropy_bytes);
    let mnemonic = AccountMnemonic::generate(&mut entropy).unwrap();

    assert_eq!(mnemonic.word_count(), 12);
    assert_eq!(mnemonic.expose_words().as_str(), field("mnemonic"));

    let account_bytes: [u8; 32] = decode_hex_field("account_id").try_into().unwrap();
    assert_eq!(
        mnemonic.derive_root_signing_key().unwrap().account_id(),
        AccountId::from_bytes(account_bytes)
    );
}

fn field(name: &str) -> &str {
    ACCOUNT_VECTOR
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .unwrap()
}

fn decode_hex_field(name: &str) -> Vec<u8> {
    data_encoding::HEXLOWER
        .decode(field(name).as_bytes())
        .unwrap()
}

#[test]
fn import_accepts_only_valid_twelve_or_twenty_four_word_english_phrases() {
    let twelve = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let twenty_four = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
    let fifteen = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon address";

    assert_eq!(AccountMnemonic::import(twelve).unwrap().word_count(), 12);
    assert_eq!(
        AccountMnemonic::import(twenty_four).unwrap().word_count(),
        24
    );
    assert_eq!(
        AccountMnemonic::import(fifteen).unwrap_err(),
        CryptoError::UnsupportedMnemonicWordCount { word_count: 15 }
    );
    assert_eq!(
        AccountMnemonic::import("abandon abandon").unwrap_err(),
        CryptoError::InvalidMnemonic
    );
}

#[test]
fn mnemonic_and_root_debug_are_redacted_and_derivation_is_deterministic() {
    let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let mnemonic = AccountMnemonic::import(phrase).unwrap();
    let first = mnemonic.derive_root_signing_key().unwrap();
    let second = mnemonic.derive_root_signing_key().unwrap();

    assert_eq!(first.account_id(), second.account_id());
    assert!(!format!("{mnemonic:?}").contains("abandon"));
    assert!(!format!("{first:?}").contains(phrase));
    assert!(format!("{first:?}").contains("[REDACTED]"));
}

#[test]
fn entropy_failure_propagates_without_a_mnemonic() {
    struct FailingEntropy;

    impl EntropySource for FailingEntropy {
        fn fill(&mut self, _: &mut [u8]) -> Result<(), EntropyError> {
            Err(EntropyError::Unavailable)
        }
    }

    assert_eq!(
        AccountMnemonic::generate(&mut FailingEntropy).unwrap_err(),
        CryptoError::EntropyUnavailable
    );
}
