//! Code text vectors: the exact spelling, the link form, forgiving case and
//! whitespace, and refusal of cut, long, mistyped or noncanonical input.

use hub_core::friend_code::{
    FriendCode, FriendCodeError, PERMANENT_CODE_BINARY_BYTES, PERMANENT_CODE_LINK_PREFIX,
    PERMANENT_CODE_MAX_INPUT_CHARS, PERMANENT_CODE_PREFIX, PERMANENT_CODE_TEXT_BYTES,
};

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
// Independently computed with Python `base64.b32encode(bytes(range(16)))`.
const GOLDEN: &str = "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4";

fn code() -> FriendCode {
    let mut fingerprint = [0_u8; PERMANENT_CODE_BINARY_BYTES];
    for (index, byte) in fingerprint.iter_mut().enumerate() {
        *byte = index as u8;
    }
    FriendCode::new(fingerprint)
}

#[test]
fn fixed_vector_and_length() {
    let value = code();
    assert_eq!(value.encode(), GOLDEN);
    assert_eq!(GOLDEN.len(), PERMANENT_CODE_TEXT_BYTES);
    assert_eq!(PERMANENT_CODE_TEXT_BYTES, 34);
    assert_eq!(FriendCode::parse(GOLDEN).unwrap(), value);
    assert_eq!(GOLDEN.parse::<FriendCode>().unwrap(), value);
    assert_eq!(value.to_string(), GOLDEN);
    assert_eq!(
        value.link(),
        format!("{PERMANENT_CODE_LINK_PREFIX}AAAQEAYEAUDAOCAJBIFQYDIOB4")
    );
}

#[test]
fn case_whitespace_and_the_link_form_parse_to_the_same_code() {
    let value = code();
    let body = &GOLDEN[PERMANENT_CODE_PREFIX.len()..];
    for spelled in [
        GOLDEN.to_ascii_lowercase(),
        format!("  {GOLDEN}\n"),
        format!("\t{}\r\n", GOLDEN.to_ascii_lowercase()),
        format!("YAPPERS: {body}"),
        format!("Yappers:{}", body.to_ascii_lowercase()),
        format!("{PERMANENT_CODE_LINK_PREFIX}{body}"),
        format!(" HTTPS://YAPPERS.IO/#{} ", body.to_ascii_lowercase()),
        format!("yappers.io/#{body}"),
    ] {
        assert_eq!(FriendCode::parse(&spelled).unwrap(), value, "{spelled:?}");
        assert!(FriendCode::is_code_text(&spelled));
    }
}

#[test]
fn cut_long_and_foreign_input_is_refused() {
    let body = &GOLDEN[PERMANENT_CODE_PREFIX.len()..];
    assert!(matches!(
        FriendCode::parse(&GOLDEN[..GOLDEN.len() - 1]),
        Err(FriendCodeError::InvalidLength)
    ));
    assert!(matches!(
        FriendCode::parse(&format!("{GOLDEN}A")),
        Err(FriendCodeError::InvalidLength)
    ));
    assert!(matches!(
        FriendCode::parse(&format!("{GOLDEN}======")),
        Err(FriendCodeError::InvalidLength)
    ));
    assert!(matches!(
        FriendCode::parse(body),
        Err(FriendCodeError::InvalidPrefix)
    ));
    assert!(matches!(
        FriendCode::parse(&format!("YAPPER:{body}")),
        Err(FriendCodeError::InvalidPrefix)
    ));
    // The fingerprint never goes in a path or a query.
    assert!(FriendCode::parse(&format!("https://yappers.io/{body}")).is_err());
    assert!(FriendCode::parse(&format!("https://yappers.io/?c={body}")).is_err());
    assert!(FriendCode::parse("4XH2K-9MQ7R").is_err());
    // The app's own open-intent scheme is no code.
    let intent = format!("yappers://people/add?invite={body}");
    assert!(!FriendCode::is_code_text(&intent));
    assert!(matches!(
        FriendCode::parse(&intent),
        Err(FriendCodeError::InvalidPrefix)
    ));
    assert!(matches!(
        FriendCode::parse(&" ".repeat(PERMANENT_CODE_MAX_INPUT_CHARS + 1)),
        Err(FriendCodeError::InvalidLength)
    ));
    assert!(matches!(
        FriendCode::parse("YAPPERS:\u{20ac}"),
        Err(FriendCodeError::InvalidEncoding)
    ));
    let mut wrong_alphabet = GOLDEN.to_owned();
    wrong_alphabet.replace_range(10..11, "1");
    assert!(matches!(
        FriendCode::parse(&wrong_alphabet),
        Err(FriendCodeError::InvalidEncoding)
    ));
}

#[test]
fn every_single_symbol_mutation_reads_as_another_code_or_is_refused() {
    let value = code();
    for index in PERMANENT_CODE_PREFIX.len()..GOLDEN.len() {
        let position = BASE32_ALPHABET
            .iter()
            .position(|byte| *byte == GOLDEN.as_bytes()[index])
            .unwrap();
        let mut changed = GOLDEN.as_bytes().to_vec();
        changed[index] = BASE32_ALPHABET[(position + 1) % BASE32_ALPHABET.len()];
        let changed = String::from_utf8(changed).unwrap();
        // No checksum: a changed code is either refused (trailing bits) or
        // names another fingerprint, whose records do not exist.
        assert_ne!(FriendCode::parse(&changed).ok(), Some(value.clone()));
    }
}

#[test]
fn nonzero_unused_trailing_bits_are_refused() {
    // 128 bits in 26 characters leave the last character's low two bits unused.
    let last = *GOLDEN.as_bytes().last().unwrap();
    let position = BASE32_ALPHABET
        .iter()
        .position(|byte| *byte == last)
        .unwrap();
    assert_eq!(position % 4, 0);
    let mut changed = GOLDEN.as_bytes().to_vec();
    *changed.last_mut().unwrap() = BASE32_ALPHABET[position + 1];
    assert!(matches!(
        FriendCode::parse(std::str::from_utf8(&changed).unwrap()),
        Err(FriendCodeError::InvalidEncoding)
    ));
}
