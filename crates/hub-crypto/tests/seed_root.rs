use bip39::{Language, Mnemonic};
use ed25519_dalek::SigningKey;
use hkdf::Hkdf;
use hub_core::ids::AccountId;
use hub_crypto::{AccountMnemonic, CryptoError, EntropyError, EntropySource};
use sha2::Sha256;

const ACCOUNT_VECTOR: &str =
    include_str!("../../../testdata/crypto-v1/hub-account-zero-entropy.txt");
const ACCOUNT_24_VECTOR: &str =
    include_str!("../../../testdata/crypto-v1/hub-account-zero-entropy-24.txt");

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
    assert_hub_derivation_fields(ACCOUNT_VECTOR, "bip39_seed", "root_signing_seed");
}

#[test]
fn twenty_four_word_official_seed_and_hub_account_vector_match() {
    let phrase = field_in(ACCOUNT_24_VECTOR, "mnemonic");
    let from_entropy = Mnemonic::from_entropy_in(
        Language::English,
        &decode_hex_in(ACCOUNT_24_VECTOR, "entropy"),
    )
    .unwrap();
    assert_eq!(from_entropy.to_string(), phrase);
    let official = Mnemonic::parse_in(Language::English, phrase).unwrap();
    assert_eq!(
        official.to_seed("TREZOR").as_slice(),
        decode_hex_in(ACCOUNT_24_VECTOR, "bip39_trezor_seed")
    );
    assert_eq!(
        official.to_seed("").as_slice(),
        decode_hex_in(ACCOUNT_24_VECTOR, "bip39_empty_seed")
    );

    let hub = AccountMnemonic::import(phrase).unwrap();
    let account_id: [u8; 32] = decode_hex_in(ACCOUNT_24_VECTOR, "account_id")
        .try_into()
        .unwrap();
    assert_eq!(hub.word_count(), 24);
    assert_eq!(
        hub.derive_root_signing_key().unwrap().account_id(),
        AccountId::from_bytes(account_id)
    );
    assert_hub_derivation_fields(ACCOUNT_24_VECTOR, "bip39_empty_seed", "root_seed");
}

fn field(name: &str) -> &str {
    field_in(ACCOUNT_VECTOR, name)
}

fn field_in<'a>(document: &'a str, name: &str) -> &'a str {
    document
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .unwrap()
}

fn decode_hex_field(name: &str) -> Vec<u8> {
    data_encoding::HEXLOWER
        .decode(field(name).as_bytes())
        .unwrap()
}

fn decode_hex_in(document: &str, name: &str) -> Vec<u8> {
    data_encoding::HEXLOWER
        .decode(field_in(document, name).as_bytes())
        .unwrap()
}

fn assert_hub_derivation_fields(document: &str, seed_field: &str, root_field: &str) {
    let mnemonic = Mnemonic::parse_in(Language::English, field_in(document, "mnemonic")).unwrap();
    let passphrase = document
        .lines()
        .find_map(|line| line.strip_prefix("bip39_passphrase="))
        .unwrap_or("");
    assert!(
        passphrase.is_empty(),
        "Hub V1 requires an empty BIP39 passphrase"
    );
    let seed = mnemonic.to_seed(passphrase);
    assert_eq!(seed.as_slice(), decode_hex_in(document, seed_field));
    let salt = if document.contains("hkdf_salt=") {
        decode_hex_in(document, "hkdf_salt")
    } else {
        b"hub.account-root.v1".to_vec()
    };
    let info = if document.contains("hkdf_info=") {
        decode_hex_in(document, "hkdf_info")
    } else {
        b"m/hub/1/account-root".to_vec()
    };
    let (_, hkdf) = Hkdf::<Sha256>::extract(Some(&salt), &seed);
    let mut root_seed = [0_u8; 32];
    hkdf.expand(&info, &mut root_seed).unwrap();
    assert_eq!(root_seed.as_slice(), decode_hex_in(document, root_field));
    let account_id = SigningKey::from_bytes(&root_seed)
        .verifying_key()
        .to_bytes();
    assert_eq!(account_id.as_slice(), decode_hex_in(document, "account_id"));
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
fn recovery_words_are_read_as_people_type_them() {
    let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let expected = AccountMnemonic::import(phrase).unwrap();
    let expected_account = expected.derive_root_signing_key().unwrap().account_id();
    for variant in [
        phrase.to_uppercase(),
        "  abandon   abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon   about  "
            .to_owned(),
        "\nabandon\tabandon  abandon abandon abandon abandon abandon abandon abandon abandon abandon about\n"
            .to_owned(),
        "\r\n\tAbandon ABANDON abandon abandon abandon abandon abandon abandon abandon abandon abandon About\t\r\n"
            .to_owned(),
    ] {
        let imported = AccountMnemonic::import(&variant).unwrap_or_else(|error| {
            panic!("recovery words should be accepted after normalisation: {error:?}")
        });
        assert_eq!(
            imported.derive_root_signing_key().unwrap().account_id(),
            expected_account,
            "{variant:?}"
        );
        assert_eq!(imported.word_count(), 12);
    }
    // A 24-word phrase reads the same through mixed tabs, newlines and case.
    let twenty_four = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
    let expected = AccountMnemonic::import(twenty_four).unwrap();
    let mixed = "\r\n\tABANDON abandon\tabandon  Abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon\tArt\r\n";
    let imported = AccountMnemonic::import(mixed).expect("24 words read through mixed whitespace");
    assert_eq!(imported.word_count(), 24);
    assert_eq!(
        imported.derive_root_signing_key().unwrap().account_id(),
        expected.derive_root_signing_key().unwrap().account_id()
    );
    // Normalisation never turns a word that is not in the list into one that is.
    assert_eq!(
        AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon notaword")
            .unwrap_err(),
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
