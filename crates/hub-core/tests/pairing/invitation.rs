//! #79 invitation code and X0 bodies: canonical shape, frames and frozen vectors.
use super::{
    encode_canonical_body, invitation, invitation_accepted, invitation_offer,
    invitation_transcript, transcript,
};
use hub_core::{
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    control::{ControlPayload, PairingBody, PairingControlError},
    ids::PairingSessionId,
    limits::{
        PAIRING_INVITATION_ACCEPTED_BYTES, PAIRING_INVITATION_BYTES,
        PAIRING_INVITATION_OFFER_BYTES, PAIRING_QR_PAYLOAD_BYTES, SMALL_EXTENSION_BYTES,
    },
    pairing::{
        PairingDirectAddresses, PairingInvitation, PairingInvitationAccepted,
        PairingInvitationOffer, PairingRelayUrls, PairingShapeError, derive_pairing_offer_digest,
        derive_pairing_transcript_digest,
    },
    wire::{PairingCarrierKind, PairingMode, PairingOfferDigest, WireVersion},
};

const GOLDEN: &str = include_str!("../../../../testdata/wire-protocol/pairing-vectors.txt");

#[test]
fn invitation_round_trips_at_its_maximum_size() {
    // The three limits are fixed estimates, pinned here; a body at the maximum extension
    // region must fit each one.
    assert_eq!(PAIRING_INVITATION_BYTES, 896 + SMALL_EXTENSION_BYTES);
    assert_eq!(
        PAIRING_INVITATION_OFFER_BYTES,
        hub_core::limits::PAIRING_SESSION_OFFER_BYTES + 8 + SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        PAIRING_INVITATION_ACCEPTED_BYTES,
        52 + SMALL_EXTENSION_BYTES
    );
    let max_ext = (0..=SMALL_EXTENSION_BYTES)
        .map(|size| super::region_growth::region(60_000, size))
        .find(|tail| tail.len() == SMALL_EXTENSION_BYTES)
        .unwrap();

    let value = invitation();
    let base = encode_canonical_body(&value).unwrap();
    let extended = [base.as_slice(), max_ext.as_slice()].concat();
    assert!(extended.len() <= PAIRING_INVITATION_BYTES);
    let read = decode_canonical_body::<PairingInvitation>(&extended).unwrap();
    assert_eq!(encode_canonical_body(&read).unwrap(), extended);

    let offer = invitation_offer();
    let base = encode_canonical_body(&offer).unwrap();
    let extended = [base.as_slice(), max_ext.as_slice()].concat();
    assert!(extended.len() <= PAIRING_INVITATION_OFFER_BYTES);
    let read = decode_canonical_body::<PairingInvitationOffer>(&extended).unwrap();
    assert_eq!(encode_canonical_body(&read).unwrap(), extended);

    let accepted = invitation_accepted();
    let base = encode_canonical_body(&accepted).unwrap();
    let extended = [base.as_slice(), max_ext.as_slice()].concat();
    assert!(extended.len() <= PAIRING_INVITATION_ACCEPTED_BYTES);
    let read = decode_canonical_body::<PairingInvitationAccepted>(&extended).unwrap();
    assert_eq!(encode_canonical_body(&read).unwrap(), extended);
}

#[test]
fn invitation_vector_is_frozen() {
    let expected = parse_vectors(GOLDEN);
    assert_eq!(
        expected.get("invitation").unwrap(),
        &encode_canonical_body(&invitation()).unwrap(),
        "the invitation body vector changed"
    );
    assert_eq!(
        expected.get("invitation-code").unwrap(),
        &hub_core::pairing_code::encode_pairing_invitation(&invitation())
            .unwrap()
            .into_bytes(),
        "the hubjoin: text vector changed"
    );
    assert_eq!(
        expected.get("invitation-offer").unwrap(),
        &encode_canonical_body(&invitation_offer()).unwrap()
    );
    assert_eq!(
        expected.get("invitation-accepted").unwrap(),
        &encode_canonical_body(&invitation_accepted()).unwrap()
    );
    assert_eq!(
        expected.get("invitation-offer-digest").unwrap(),
        &derive_pairing_offer_digest(&invitation_offer().offer)
            .unwrap()
            .as_bytes()
            .to_vec()
    );
    assert_eq!(
        expected.get("invitation-transcript").unwrap(),
        &encode_canonical_body(&invitation_transcript()).unwrap()
    );
    assert_eq!(
        expected.get("invitation-transcript-digest").unwrap(),
        &derive_pairing_transcript_digest(&invitation_transcript())
            .unwrap()
            .as_bytes()
            .to_vec()
    );
}

#[test]
fn invitation_refuses_zero_fields_missing_route_and_another_mode() {
    let mut value = invitation();
    value.session_id = PairingSessionId::from_bytes([0; 16]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ZeroSessionId)
    );

    let mut value = invitation();
    value.expires_at_ms = 0;
    assert_eq!(value.validate_shape(), Err(PairingShapeError::ZeroExpiry));

    let mut value = invitation();
    value.approver_endpoint_id = hub_core::ids::IrohEndpointId::from_bytes([0; 32]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ZeroEndpointId)
    );

    let mut value = invitation();
    value.session_secret = hub_core::pairing::PairingSessionSecret::from_bytes([0; 32]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ZeroSessionSecret)
    );

    let mut value = invitation();
    value.direct_addresses = PairingDirectAddresses::new(Vec::new()).unwrap();
    value.relay_urls = PairingRelayUrls::new(Vec::new()).unwrap();
    assert_eq!(value.validate_shape(), Err(PairingShapeError::MissingRoute));

    let mut value = invitation();
    value.direct_addresses =
        PairingDirectAddresses::new(vec![super::direct("127.0.0.1:04041")]).unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidDirectAddresses)
    );

    let mut value = invitation();
    value.mode = PairingMode::QR;
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::UnknownMode(1))
    );
}

#[test]
fn invitation_debug_redacts_the_secret() {
    let value = invitation();
    let debug = format!("{value:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("172, 172"));
    assert!(!debug.contains("127.0.0.1"));
    assert!(!debug.contains("relay.example"));
    assert!(format!("{:?}", invitation_offer()).contains("PairingInvitationOffer"));
    assert!(format!("{:?}", invitation_accepted()).contains("[REDACTED]"));
}

#[test]
fn invitation_kinds_and_mode_are_odd_and_unknown_to_a_reader_without_them() {
    assert_eq!(PairingCarrierKind::INVITATION_OFFER.code(), 23);
    assert_eq!(PairingCarrierKind::INVITATION_ACCEPTED.code(), 25);
    assert_eq!(PairingCarrierKind::INVITATION_OFFER.code() % 2, 1);
    assert_eq!(PairingCarrierKind::INVITATION_ACCEPTED.code() % 2, 1);
    assert_eq!(PairingMode::INVITATION.code(), 3);
    assert_eq!(PairingMode::INVITATION.code() % 2, 1);
    for code in [14_u16, 16, 18, 20, 22, 24] {
        assert_eq!(PairingCarrierKind::from_code(code).unwrap().code(), code);
        assert!(!PairingCarrierKind::RESERVED.contains(&code));
    }
    let mut value = invitation_offer();
    value.offer.mode = PairingMode::from_code(2).unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::UnknownMode(2))
    );
}

#[test]
fn invitation_body_with_an_unknown_critical_ext_field_is_unknown() {
    let bytes = encode_canonical_body(&invitation()).unwrap();
    let critical = [
        bytes.as_slice(),
        super::region_growth::region(60_001, 1).as_slice(),
    ]
    .concat();
    assert!(matches!(
        decode_canonical_body::<PairingInvitation>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(
            60_001
        )))
    ));
}

#[test]
fn invitation_offer_frame_refuses_an_envelope_that_differs_from_its_offer() {
    let offer = invitation_offer();
    let body = PairingBody::from_invitation_offer(&offer).unwrap();
    assert_eq!(body.decode_invitation_offer().unwrap(), offer);

    let mut wrong_session = body.clone();
    wrong_session.session_id = PairingSessionId::from_bytes([99; 16]);
    assert_eq!(
        wrong_session.decode_invitation_offer(),
        Err(PairingControlError::SessionMismatch)
    );
    let mut wrong_expiry = body.clone();
    wrong_expiry.expires_at_ms += 1;
    assert_eq!(
        wrong_expiry.decode_invitation_offer(),
        Err(PairingControlError::SessionMismatch)
    );
    let mut wrong_kind = body;
    wrong_kind.control_kind = PairingCarrierKind::INVITATION_ACCEPTED;
    assert_eq!(
        wrong_kind.decode_invitation_offer(),
        Err(PairingControlError::UnexpectedKind)
    );
}

#[test]
fn invitation_accepted_frame_refuses_another_session_or_digest() {
    let offer = invitation_offer();
    let accepted = invitation_accepted();
    let body = PairingBody::from_invitation_accepted(&offer.offer, &accepted).unwrap();
    assert_eq!(
        body.decode_invitation_accepted_for(&offer.offer).unwrap(),
        accepted
    );

    let mut wrong_session = accepted.clone();
    wrong_session.session_id = PairingSessionId::from_bytes([99; 16]);
    let wrong_session_body = PairingBody {
        ext: Default::default(),
        version: WireVersion::new(),
        control_kind: PairingCarrierKind::INVITATION_ACCEPTED,
        session_id: offer.offer.session_id,
        expires_at_ms: offer.offer.expires_at_ms,
        schema_version: 1,
        payload: ControlPayload::new(encode_canonical_body(&wrong_session).unwrap()).unwrap(),
    };
    assert_eq!(
        wrong_session_body.decode_invitation_accepted_for(&offer.offer),
        Err(PairingControlError::InvalidPayload)
    );

    let mut wrong_digest = accepted;
    wrong_digest.offer_digest = PairingOfferDigest::from_bytes([0x55; 32]);
    let wrong_digest_body = PairingBody {
        ext: Default::default(),
        version: WireVersion::new(),
        control_kind: PairingCarrierKind::INVITATION_ACCEPTED,
        session_id: offer.offer.session_id,
        expires_at_ms: offer.offer.expires_at_ms,
        schema_version: 1,
        payload: ControlPayload::new(encode_canonical_body(&wrong_digest).unwrap()).unwrap(),
    };
    assert_eq!(
        wrong_digest_body.decode_invitation_accepted_for(&offer.offer),
        Err(PairingControlError::InvalidPayload)
    );
}

#[test]
fn transcript_refuses_mixed_pairing_modes() {
    let mut value = invitation_transcript();
    value.challenge.mode = PairingMode::QR;
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::TranscriptModeMismatch)
    );

    let mut value = invitation_transcript();
    value.offer.mode = PairingMode::QR;
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::TranscriptModeMismatch)
    );
}

#[test]
fn transcript_digest_differs_between_forward_and_invitation_mode() {
    let forward = transcript();
    let invitation = invitation_transcript();
    assert_ne!(
        derive_pairing_transcript_digest(&forward).unwrap(),
        derive_pairing_transcript_digest(&invitation).unwrap()
    );
    assert!(PAIRING_INVITATION_BYTES <= PAIRING_QR_PAYLOAD_BYTES);
    assert_eq!(SMALL_EXTENSION_BYTES, 256);
}

fn parse_vectors(input: &str) -> std::collections::BTreeMap<&str, Vec<u8>> {
    input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, hex) = line.split_once('=').unwrap();
            assert_eq!(hex.len() % 2, 0);
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
                .collect();
            (name, bytes)
        })
        .collect()
}
