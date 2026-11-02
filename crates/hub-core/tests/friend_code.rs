//! Current permanent-code vectors retain spelling, mutation and canonical trailing-bit checks.

use hub_core::friend_code::{
    FriendCode, FriendCodeError, PERMANENT_CODE_BINARY_BYTES, PERMANENT_CODE_PREFIX,
    PERMANENT_CODE_TEXT_BYTES,
};

const BASE64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const GOLDEN: &str =
    "yapcode1:ASIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiEREREREREREREREREREREa_VzGA";
fn code() -> FriendCode {
    FriendCode::new([0x22; 32], [0x11; 16])
}

#[test]
fn fixed_friend_code_vector_and_binary_shape() {
    let value = code();
    let binary = value.binary();
    // Independently computed with Python BLAKE3 derive_key and scalar Base64URL.
    assert_eq!(value.encode(), GOLDEN);
    assert_eq!(binary.len(), PERMANENT_CODE_BINARY_BYTES);
    assert_eq!(value.encode().len(), PERMANENT_CODE_TEXT_BYTES);
    assert_eq!(binary[0], 1);
    assert_eq!(&binary[1..33], &[0x22; 32]);
    assert_eq!(&binary[33..49], &[0x11; 16]);
    assert_eq!(&binary[49..], &[0xaf, 0xd5, 0xcc, 0x60]);
    assert!(FriendCode::parse(GOLDEN).unwrap() == value);
    assert!(FriendCode::from_binary(&binary).unwrap() == value);
    assert!(GOLDEN.parse::<FriendCode>().unwrap() == value);
    assert_eq!(value.to_string(), GOLDEN);
}

#[test]
fn display_spelling_is_exact_and_has_no_retired_normalization() {
    let encoded = code().encode();
    assert_eq!(encoded.len(), 80);
    assert_eq!(
        encoded.strip_prefix(PERMANENT_CODE_PREFIX).unwrap().len(),
        71
    );
    for changed in [
        encoded.to_ascii_uppercase(),
        format!(" {encoded}"),
        format!("{encoded} "),
        encoded.replace(':', ": "),
        format!("{encoded}="),
    ] {
        assert!(FriendCode::parse(&changed).is_err());
    }
    assert!(FriendCode::parse("hub1-yret-nret-nret-nret-nret-nret-nre1-1da").is_err());
}

#[test]
fn every_single_payload_symbol_mutation_is_rejected() {
    let encoded = code().encode();
    for index in PERMANENT_CODE_PREFIX.len()..encoded.len() {
        let position = BASE64URL_ALPHABET
            .iter()
            .position(|byte| *byte == encoded.as_bytes()[index])
            .unwrap();
        let mut changed = encoded.as_bytes().to_vec();
        changed[index] = BASE64URL_ALPHABET[(position + 1) % BASE64URL_ALPHABET.len()];
        assert!(
            FriendCode::parse(std::str::from_utf8(&changed).unwrap()).is_err(),
            "mutation at {index}"
        );
    }
}

#[test]
fn parser_rejects_prefix_alphabet_family_checksum_and_lengths() {
    let encoded = code().encode();
    assert!(matches!(
        FriendCode::parse(&encoded.replace("yapcode1:", "yapcode2:")),
        Err(FriendCodeError::InvalidPrefix)
    ));
    let mut invalid_alphabet = encoded.clone();
    invalid_alphabet.replace_range(encoded.len() - 1.., "*");
    assert!(matches!(
        FriendCode::parse(&invalid_alphabet),
        Err(FriendCodeError::InvalidEncoding)
    ));
    let mut wrong_family = code().binary();
    wrong_family[0] = 2;
    assert!(matches!(
        FriendCode::from_binary(&wrong_family),
        Err(FriendCodeError::UnsupportedFamily)
    ));
    let mut wrong_checksum = code().binary();
    wrong_checksum[52] ^= 1;
    assert!(matches!(
        FriendCode::from_binary(&wrong_checksum),
        Err(FriendCodeError::ChecksumMismatch)
    ));
    assert!(FriendCode::from_binary(&wrong_checksum[..52]).is_err());
    assert!(FriendCode::parse("yapcode1:short").is_err());
    assert!(FriendCode::parse(&(encoded + "x")).is_err());
    assert!(FriendCode::parse(&" ".repeat(PERMANENT_CODE_TEXT_BYTES * 4 + 1)).is_err());
    assert!(matches!(
        FriendCode::parse("yapcode1:\u{20ac}"),
        Err(FriendCodeError::InvalidEncoding)
    ));
}

#[test]
fn parser_rejects_nonzero_unused_trailing_bits() {
    let encoded = code().encode();
    let last = *encoded.as_bytes().last().unwrap();
    let position = BASE64URL_ALPHABET
        .iter()
        .position(|byte| *byte == last)
        .unwrap();
    assert_eq!(position % 4, 0);
    let mut changed = encoded.into_bytes();
    *changed.last_mut().unwrap() = BASE64URL_ALPHABET[position + 1];
    assert!(matches!(
        FriendCode::parse(std::str::from_utf8(&changed).unwrap()),
        Err(FriendCodeError::InvalidEncoding)
    ));
}
