use hkdf::Hkdf;
use sha2::Sha256;

use crate::provider::{open_payload, seal_payload};

const HKDF_VECTOR: &str = include_str!("../../../testdata/crypto-v1/rfc5869-sha256-test-1.txt");
const XCHACHA_VECTOR: &str =
    include_str!("../../../testdata/crypto-v1/xchacha20poly1305-draft-a1.txt");

#[test]
fn rfc5869_sha256_test_one_and_domain_changes_match_exactly() {
    let ikm = decode_hex(HKDF_VECTOR, "ikm");
    let salt = decode_hex(HKDF_VECTOR, "salt");
    let info = decode_hex(HKDF_VECTOR, "info");
    let expected_prk = decode_hex(HKDF_VECTOR, "prk");
    let expected_okm = decode_hex(HKDF_VECTOR, "okm");
    assert_eq!(
        expected_okm.len(),
        field(HKDF_VECTOR, "length").parse::<usize>().unwrap()
    );
    let (prk, hkdf) = Hkdf::<Sha256>::extract(Some(&salt), &ikm);
    assert_eq!(prk.as_slice(), expected_prk);
    let mut okm = vec![0_u8; expected_okm.len()];
    hkdf.expand(&info, &mut okm).unwrap();
    assert_eq!(okm, expected_okm);

    let (_, wrong_salt) = Hkdf::<Sha256>::extract(Some(b"wrong salt"), &ikm);
    let mut wrong = vec![0_u8; expected_okm.len()];
    wrong_salt.expand(&info, &mut wrong).unwrap();
    assert_ne!(wrong, expected_okm);
    hkdf.expand(b"wrong info", &mut wrong).unwrap();
    assert_ne!(wrong, expected_okm);
    assert!(hkdf.expand(&info, &mut vec![0_u8; 255 * 32 + 1]).is_err());
}

#[test]
fn xchacha20poly1305_draft_a1_matches_and_rejects_tamper() {
    let key: [u8; 32] = decode_hex(XCHACHA_VECTOR, "key").try_into().unwrap();
    let nonce: [u8; 24] = decode_hex(XCHACHA_VECTOR, "nonce").try_into().unwrap();
    let aad = decode_hex(XCHACHA_VECTOR, "aad");
    let plaintext = decode_hex(XCHACHA_VECTOR, "plaintext");
    let expected = decode_hex(XCHACHA_VECTOR, "ciphertext_and_tag");

    let ciphertext = seal_payload(&key, &nonce, &plaintext, &aad).unwrap();
    assert_eq!(ciphertext, expected);
    assert_eq!(
        open_payload(&key, &nonce, &ciphertext, &aad).unwrap(),
        plaintext
    );

    let mut tampered = ciphertext;
    tampered[0] ^= 1;
    assert!(open_payload(&key, &nonce, &tampered, &aad).is_err());
    assert!(open_payload(&key, &nonce, &expected, b"wrong aad").is_err());
}

fn decode_hex(document: &str, name: &str) -> Vec<u8> {
    data_encoding::HEXLOWER
        .decode(field(document, name).as_bytes())
        .unwrap()
}

fn field<'a>(document: &'a str, name: &str) -> &'a str {
    document
        .lines()
        .find_map(|line| line.split_once('=').filter(|(key, _)| *key == name))
        .map(|(_, value)| value)
        .unwrap()
}
