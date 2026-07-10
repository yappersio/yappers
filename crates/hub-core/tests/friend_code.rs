use hub_core::{
    friend_code::{FriendCodeError, FriendCodeV1},
    limits::{FRIEND_CODE_BINARY_BYTES, FRIEND_CODE_VISIBLE_CHARS, FRIEND_CODE_ZBASE32_CHARS},
    wire::FriendSubmissionSecretV1,
};

const ZBASE32_ALPHABET: &[u8; 32] = b"ybndrfg8ejkmcpqxot1uwisza345h769";

fn code() -> FriendCodeV1 {
    FriendCodeV1::new(FriendSubmissionSecretV1::from_bytes([0x11; 16]))
}

#[test]
fn fixed_friend_code_vector_and_binary_shape() {
    let value = code();
    let encoded = value.encode();
    let binary = value.binary();

    assert_eq!(encoded, "hub1-yret-nret-nret-nret-nret-nret-nre1-1da");
    assert_eq!(
        binary,
        [
            0x01, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11,
            0x11, 0x11, 0x11, 0x29, 0x0f,
        ]
    );
    assert_eq!(encoded.len(), FRIEND_CODE_VISIBLE_CHARS);
    assert_eq!(binary.len(), FRIEND_CODE_BINARY_BYTES);
    assert_eq!(binary[0], 1);
    assert_eq!(&binary[1..17], &[0x11; 16]);
    assert_eq!(FriendCodeV1::parse(&encoded).unwrap(), value);
    assert_eq!(FriendCodeV1::from_binary(&binary).unwrap(), value);
}

#[test]
fn display_grouping_and_normalization_are_exact() {
    let encoded = code().encode();
    let groups: Vec<&str> = encoded[5..].split('-').collect();
    assert_eq!(groups.len(), 8);
    assert!(groups[..7].iter().all(|group| group.len() == 4));
    assert_eq!(groups[7].len(), 3);
    assert_eq!(groups.concat().len(), FRIEND_CODE_ZBASE32_CHARS);

    assert_eq!(
        FriendCodeV1::parse(&encoded.to_ascii_uppercase()).unwrap(),
        code()
    );
    assert_eq!(
        FriendCodeV1::parse(&encoded.replace('-', " - ")).unwrap(),
        code()
    );
    assert_eq!(
        FriendCodeV1::parse(&encoded.replace('-', "")).unwrap(),
        code()
    );
}

#[test]
fn every_single_payload_symbol_mutation_is_rejected() {
    let encoded = code().encode();
    for index in 5..encoded.len() {
        let current = encoded.as_bytes()[index];
        let Some(position) = ZBASE32_ALPHABET.iter().position(|byte| *byte == current) else {
            continue;
        };
        let mut mutated = encoded.clone().into_bytes();
        mutated[index] = ZBASE32_ALPHABET[(position + 1) % ZBASE32_ALPHABET.len()];
        let mutated = String::from_utf8(mutated).unwrap();
        assert!(
            FriendCodeV1::parse(&mutated).is_err(),
            "mutation at {index}"
        );
    }
}

#[test]
fn parser_rejects_prefix_alphabet_version_checksum_and_lengths() {
    let encoded = code().encode();
    let mut wrong_prefix = encoded.clone();
    wrong_prefix.replace_range(..4, "nope");
    assert_eq!(
        FriendCodeV1::parse(&wrong_prefix),
        Err(FriendCodeError::InvalidPrefix)
    );

    let mut invalid_alphabet = encoded.clone();
    invalid_alphabet.replace_range(encoded.len() - 1.., "0");
    assert_eq!(
        FriendCodeV1::parse(&invalid_alphabet),
        Err(FriendCodeError::InvalidAlphabet)
    );

    let mut wrong_version = code().binary();
    wrong_version[0] = 2;
    assert_eq!(
        FriendCodeV1::from_binary(&wrong_version),
        Err(FriendCodeError::UnsupportedVersion(2))
    );

    let mut wrong_checksum = code().binary();
    wrong_checksum[18] ^= 1;
    assert_eq!(
        FriendCodeV1::from_binary(&wrong_checksum),
        Err(FriendCodeError::ChecksumMismatch)
    );
    assert!(FriendCodeV1::from_binary(&wrong_checksum[..18]).is_err());
    assert!(FriendCodeV1::parse("hub1-short").is_err());
    assert!(FriendCodeV1::parse(&format!("{}x", encoded)).is_err());
    assert_eq!(
        FriendCodeV1::parse(&" ".repeat(FRIEND_CODE_VISIBLE_CHARS * 4 + 1)),
        Err(FriendCodeError::InputTooLong)
    );
    assert_eq!(
        FriendCodeV1::parse("hub1-bad-code-\u{20ac}"),
        Err(FriendCodeError::NonAscii)
    );
}

#[test]
fn parser_rejects_nonzero_unused_trailing_bits() {
    let encoded = code().encode();
    let last = encoded.as_bytes()[encoded.len() - 1];
    let position = ZBASE32_ALPHABET
        .iter()
        .position(|byte| *byte == last)
        .unwrap();
    assert_eq!(position % 8, 0);

    let mut noncanonical = encoded.into_bytes();
    let last_index = noncanonical.len() - 1;
    noncanonical[last_index] = ZBASE32_ALPHABET[position + 1];
    assert_eq!(
        FriendCodeV1::parse(&String::from_utf8(noncanonical).unwrap()),
        Err(FriendCodeError::NonCanonicalEncoding)
    );
}
