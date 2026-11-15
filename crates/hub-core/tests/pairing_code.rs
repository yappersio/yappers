#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use data_encoding::{Encoding, Specification};
use hub_core::{
    bounded::BoundedString,
    ids::{DeviceId, IrohEndpointId, PairingSessionId},
    limits::{PAIRING_INVITATION_BYTES, PAIRING_QR_PAYLOAD_BYTES, PAIRING_QR_VISIBLE_CHARS},
    pairing::{
        PairingDirectAddresses, PairingInvitation, PairingQrPayload, PairingRelayUrls,
        PairingSessionOffer, PairingSessionSecret,
    },
    pairing_code::{
        PAIRING_INVITATION_PREFIX, PAIRING_QR_PREFIX, PairingCode, PairingCodeError,
        decode_pairing_code, decode_pairing_invitation, decode_pairing_qr,
        encode_pairing_invitation, encode_pairing_qr,
    },
    wire::{Ed25519PublicKey, PairingMode, PairingNonce, WireVersion, X25519PublicKey},
};

const ZBASE32_ALPHABET: &str = "ybndrfg8ejkmcpqxot1uwisza345h769";

#[test]
fn pairing_qr_text_round_trips_exact_canonical_payload() {
    let payload = qr_payload();
    let canonical = encode_canonical_body(&payload).unwrap();
    let encoded = encode_pairing_qr(&payload).unwrap();

    assert!(encoded.starts_with(PAIRING_QR_PREFIX));
    assert!(encoded.len() <= PAIRING_QR_VISIBLE_CHARS);
    assert!(!encoded.contains('='));
    assert!(
        encoded[PAIRING_QR_PREFIX.len()..]
            .bytes()
            .all(|byte| ZBASE32_ALPHABET.as_bytes().contains(&byte))
    );
    assert_eq!(
        encoded,
        format!("{PAIRING_QR_PREFIX}{}", zbase32().encode(&canonical))
    );
    assert_eq!(decode_pairing_qr(&encoded).unwrap(), payload);
}

#[test]
fn pairing_qr_text_rejects_non_ascii_prefix_case_and_invalid_characters() {
    let encoded = encode_pairing_qr(&qr_payload()).unwrap();

    assert_eq!(
        decode_pairing_qr("hubpair:y\u{20ac}"),
        Err(PairingCodeError::NonAscii)
    );
    assert_eq!(
        decode_pairing_qr(&encoded.replacen(PAIRING_QR_PREFIX, "Hubpair:", 1)),
        Err(PairingCodeError::InvalidPrefix)
    );
    assert_eq!(
        decode_pairing_qr(&encoded.replacen(PAIRING_QR_PREFIX, "pair:", 1)),
        Err(PairingCodeError::InvalidPrefix)
    );

    let mut invalid = encoded.into_bytes();
    invalid[PAIRING_QR_PREFIX.len()] = b'0';
    assert_eq!(
        decode_pairing_qr(std::str::from_utf8(&invalid).unwrap()),
        Err(PairingCodeError::InvalidAlphabet)
    );
}

#[test]
fn pairing_qr_text_rejects_oversized_and_trailing_bit_aliases() {
    assert_eq!(
        decode_pairing_qr("hubpair:y"),
        Err(PairingCodeError::NonCanonicalEncoding)
    );
    assert_eq!(
        decode_pairing_qr(&format!(
            "{PAIRING_QR_PREFIX}{}",
            "y".repeat(PAIRING_QR_VISIBLE_CHARS)
        )),
        Err(PairingCodeError::InputTooLong)
    );

    let mut payload = qr_payload();
    payload.offer.relay_urls = PairingRelayUrls::new(vec![
        BoundedString::new("https://relayx.example/".to_owned()).unwrap(),
    ])
    .unwrap();
    let canonical = encode_canonical_body(&payload).unwrap();
    let mut alias = encode_pairing_qr(&payload).unwrap().into_bytes();
    let trailing_bits = 5 - (canonical.len() * 8 % 5);
    assert!((1..5).contains(&trailing_bits));
    let last = alias.last_mut().unwrap();
    let index = ZBASE32_ALPHABET
        .as_bytes()
        .iter()
        .position(|candidate| candidate == last)
        .unwrap();
    assert_eq!(index & ((1 << trailing_bits) - 1), 0);
    *last = ZBASE32_ALPHABET.as_bytes()[index | 1];

    assert_eq!(
        decode_pairing_qr(std::str::from_utf8(&alias).unwrap()),
        Err(PairingCodeError::NonCanonicalEncoding)
    );
}

#[test]
fn pairing_qr_text_rejects_invalid_canonical_payload_and_shape() {
    let full_size_invalid = vec![0_u8; PAIRING_QR_PAYLOAD_BYTES];
    let invalid_text = format!(
        "{PAIRING_QR_PREFIX}{}",
        zbase32().encode(&full_size_invalid)
    );
    assert_eq!(invalid_text.len(), PAIRING_QR_VISIBLE_CHARS);
    assert_eq!(
        decode_pairing_qr(&invalid_text),
        Err(PairingCodeError::InvalidPayload)
    );

    let payload = qr_payload();
    let mut invalid_shape = encode_canonical_body(&payload).unwrap();
    let secret_offset = invalid_shape.len() - 32;
    invalid_shape[secret_offset..].fill(0);
    let invalid_shape_text = format!("{PAIRING_QR_PREFIX}{}", zbase32().encode(&invalid_shape));
    assert_eq!(
        decode_pairing_qr(&invalid_shape_text),
        Err(PairingCodeError::InvalidPayload)
    );

    let zero_secret = PairingQrPayload {
        session_secret: PairingSessionSecret::from_bytes([0; 32]),
        ..qr_payload()
    };
    assert_eq!(
        encode_pairing_qr(&zero_secret),
        Err(PairingCodeError::InvalidPayload)
    );
}

#[test]
fn pairing_qr_errors_and_payload_debug_do_not_disclose_secret() {
    let payload = qr_payload();
    let encoded = encode_pairing_qr(&payload).unwrap();
    let error = decode_pairing_qr(&format!("{encoded}y")).unwrap_err();

    assert!(!format!("{payload:?}").contains("171"));
    assert!(!format!("{error:?}").contains(&encoded));
    assert!(!error.to_string().contains(&encoded));
}

fn qr_payload() -> PairingQrPayload {
    PairingQrPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        offer: PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: PairingSessionId::from_bytes([1; 16]),
            expires_at_ms: 300_001,
            initiator_endpoint_id: IrohEndpointId::from_bytes([2; 32]),
            initiator_device_id: DeviceId::from_bytes([3; 32]),
            proposed_device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([4; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([5; 32]),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::new("127.0.0.1:4040".to_owned()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(vec![
                BoundedString::new("https://relay.example/".to_owned()).unwrap(),
            ])
            .unwrap(),
            initiator_nonce: PairingNonce::from_bytes([6; 32]),
        },
        session_secret: PairingSessionSecret::from_bytes([0xab; 32]),
    }
}

fn zbase32() -> Encoding {
    let mut specification = Specification::new();
    specification.symbols.push_str(ZBASE32_ALPHABET);
    specification.check_trailing_bits = true;
    specification.encoding().unwrap()
}

fn invitation() -> PairingInvitation {
    PairingInvitation {
        version: WireVersion::new(),
        mode: PairingMode::INVITATION,
        session_id: PairingSessionId::from_bytes([7; 16]),
        expires_at_ms: 300_001,
        approver_endpoint_id: IrohEndpointId::from_bytes([8; 32]),
        direct_addresses: PairingDirectAddresses::new(vec![
            BoundedString::new("127.0.0.1:4041".to_owned()).unwrap(),
        ])
        .unwrap(),
        relay_urls: PairingRelayUrls::new(vec![
            BoundedString::new("https://relay.example/".to_owned()).unwrap(),
        ])
        .unwrap(),
        session_secret: PairingSessionSecret::from_bytes([0xac; 32]),
        ext: Default::default(),
    }
}

#[test]
fn invitation_code_round_trips_and_refuses_non_canonical_text() {
    let value = invitation();
    let canonical = encode_canonical_body(&value).unwrap();
    let encoded = encode_pairing_invitation(&value).unwrap();

    assert!(canonical.len() <= PAIRING_INVITATION_BYTES);
    assert!(encoded.starts_with(PAIRING_INVITATION_PREFIX));
    assert!(encoded.len() <= PAIRING_QR_VISIBLE_CHARS);
    assert!(!encoded.contains('='));
    assert!(
        encoded[PAIRING_INVITATION_PREFIX.len()..]
            .bytes()
            .all(|byte| ZBASE32_ALPHABET.as_bytes().contains(&byte))
    );
    assert_eq!(
        encoded,
        format!(
            "{PAIRING_INVITATION_PREFIX}{}",
            zbase32().encode(&canonical)
        )
    );
    assert_eq!(decode_pairing_invitation(&encoded).unwrap(), value);

    assert_eq!(
        decode_pairing_invitation("hubjoin:y"),
        Err(PairingCodeError::NonCanonicalEncoding)
    );
    assert_eq!(
        decode_pairing_invitation(&encoded.replacen(PAIRING_INVITATION_PREFIX, "Hubjoin:", 1)),
        Err(PairingCodeError::InvalidPrefix)
    );
    let mut invalid = encoded.into_bytes();
    invalid[PAIRING_INVITATION_PREFIX.len()] = b'0';
    assert_eq!(
        decode_pairing_invitation(std::str::from_utf8(&invalid).unwrap()),
        Err(PairingCodeError::InvalidAlphabet)
    );
}

#[test]
fn pairing_code_dispatches_on_its_prefix() {
    let qr = encode_pairing_qr(&qr_payload()).unwrap();
    let join = encode_pairing_invitation(&invitation()).unwrap();
    assert!(matches!(
        decode_pairing_code(&qr).unwrap(),
        PairingCode::Offer(_)
    ));
    assert!(matches!(
        decode_pairing_code(&join).unwrap(),
        PairingCode::Invitation(_)
    ));
    assert_eq!(
        decode_pairing_code("hubpair:"),
        Err(PairingCodeError::InvalidPayload)
    );
    assert_eq!(
        decode_pairing_code("hubjoin:"),
        Err(PairingCodeError::InvalidPayload)
    );
    assert_eq!(
        decode_pairing_code("pairing:y"),
        Err(PairingCodeError::InvalidPrefix)
    );
    assert_eq!(
        decode_pairing_code("hubjoin:y\u{20ac}"),
        Err(PairingCodeError::NonAscii)
    );
    let debug = format!("{:?}", decode_pairing_code(&join).unwrap());
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains(&join[..8]));
}

#[test]
fn hubpair_code_refuses_an_invitation_mode_offer() {
    let mut payload = qr_payload();
    payload.offer.mode = PairingMode::INVITATION;
    assert_eq!(
        encode_pairing_qr(&payload),
        Err(PairingCodeError::InvalidPayload)
    );
    assert_eq!(
        payload.validate_shape(),
        Err(hub_core::pairing::PairingShapeError::UnknownMode(3))
    );
}

#[test]
fn a_pairing_code_from_a_newer_app_is_unsupported_and_a_broken_one_invalid() {
    let canonical = encode_canonical_body(&qr_payload()).unwrap();
    let text = |bytes: &[u8]| format!("{PAIRING_QR_PREFIX}{}", zbase32().encode(bytes));
    // A critical extension field (61) this build does not know closes the payload.
    let newer = [canonical.as_slice(), &[3, 61, 1, 9]].concat();
    assert_eq!(
        decode_pairing_qr(&text(&newer)),
        Err(PairingCodeError::Unsupported)
    );
    // An ignorable one (60) is kept and the code still reads.
    let ignorable = [canonical.as_slice(), &[3, 60, 1, 9]].concat();
    assert!(decode_pairing_qr(&text(&ignorable)).is_ok());
    // A region that overruns itself is malformed, not newer.
    let broken = [canonical.as_slice(), &[3, 61, 5, 9]].concat();
    assert_eq!(
        decode_pairing_qr(&text(&broken)),
        Err(PairingCodeError::InvalidPayload)
    );
}
