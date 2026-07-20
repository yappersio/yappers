use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body, encode_canonical_body},
    control::{PairingBody, PairingControlError},
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    limits::{
        DEVICE_SYNC_CONTROL_BODY_BYTES, DIRECT_ADDRESS_STRING_BYTES, ENDPOINT_DIRECT_ADDRESSES,
        MANIFEST_PROOF_BYTES, PAIRING_APPROVER_CHALLENGE_BYTES,
        PAIRING_AUTHORIZATION_PROPOSAL_BYTES, PAIRING_AUTHORIZATION_REQUEST_BYTES,
        PAIRING_COMPLETION_BYTES, PAIRING_CONFIRMATION_BYTES, PAIRING_DIRECT_ADDRESSES,
        PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES, PAIRING_QR_PAYLOAD_BYTES,
        PAIRING_QR_VISIBLE_CHARS, PAIRING_QR_ZBASE32_CHARS, PAIRING_RELAY_URLS,
        PAIRING_SESSION_CONTROL_TTL_MS, PAIRING_SESSION_OFFER_BYTES, RELAY_URL_BYTES, RELAY_URLS,
    },
    manifest::{
        ActiveDeviceEntry, DeviceManifest, ManifestGovernanceProof, ManifestIdBody,
        ManifestProofBytes, TransportBinding, TransportBindingUnsigned, derive_manifest_id,
    },
    pairing::{
        PAIRING_SESSION_SECRET_BYTES, PairingApproverChallenge, PairingAuthorizationProposal,
        PairingAuthorizationRequest, PairingCompletion, PairingConfirmation,
        PairingDirectAddresses, PairingPreAuthorizationTranscript, PairingQrPayload,
        PairingRelayUrls, PairingSessionOffer, PairingSessionSecret, PairingShapeError,
        derive_pairing_transcript_digest,
    },
    wire::{
        Ed25519PublicKey, Ed25519Signature, HpkeEncapsulation, PairingCarrierKind,
        PairingConfirmationCiphertext, PairingConfirmationDigest, PairingConfirmationRole,
        PairingMode, PairingNonce, PairingTranscriptDigest, WireVersion, X25519PublicKey,
    },
};
use zeroize::ZeroizeOnDrop;

const GOLDEN: &str = include_str!("../../../testdata/wire-protocol/pairing-vectors.txt");

#[test]
fn pairing_offer_and_qr_payload_round_trip_with_redacted_debug() {
    let offer = offer();
    let offer_bytes = encode_canonical_body(&offer).unwrap();
    assert_eq!(
        decode_canonical_body::<PairingSessionOffer>(&offer_bytes).unwrap(),
        offer
    );
    assert!(offer_bytes.len() <= PAIRING_SESSION_OFFER_BYTES);
    let offer_debug = format!("{offer:?}");
    assert!(!offer_debug.contains("127.0.0.1"));
    assert!(!offer_debug.contains("relay.example"));

    let qr = qr_payload();
    let qr_bytes = encode_canonical_body(&qr).unwrap();
    let decoded = decode_canonical_body::<PairingQrPayload>(&qr_bytes).unwrap();
    assert_eq!(decoded, qr);
    assert!(qr_bytes.len() <= PAIRING_QR_PAYLOAD_BYTES);
    let qr_debug = format!("{qr:?}");
    assert!(qr_debug.contains("[REDACTED]"));
    assert!(!qr_debug.contains("171"));
}

#[test]
fn pairing_public_transcript_round_trips_with_redacted_debug() {
    let challenge = challenge();
    let challenge_bytes = encode_canonical_body(&challenge).unwrap();
    assert_eq!(
        decode_canonical_body::<PairingApproverChallenge>(&challenge_bytes).unwrap(),
        challenge
    );
    assert!(challenge_bytes.len() <= PAIRING_APPROVER_CHALLENGE_BYTES);
    let challenge_debug = format!("{challenge:?}");
    assert!(!challenge_debug.contains("07070707"));
    assert!(!challenge_debug.contains("08080808"));
    assert!(!challenge_debug.contains("11, 11"));
    assert!(!challenge_debug.contains("10.0.0.9:4040"));
    assert!(!challenge_debug.contains("current-relay.example"));
    assert!(!challenge_debug.contains("18, 18"));

    let transcript = transcript();
    let transcript_bytes = encode_canonical_body(&transcript).unwrap();
    assert_eq!(
        decode_canonical_body::<PairingPreAuthorizationTranscript>(&transcript_bytes).unwrap(),
        transcript
    );
    assert!(transcript_bytes.len() <= PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES);
    assert!(!format!("{transcript:?}").contains("127.0.0.1"));
}

#[test]
fn approver_current_route_binding_is_exact_and_monotonic() {
    challenge().validate_shape().unwrap();

    let mut value = challenge();
    value.approver_transport_binding.unsigned.device_id = DeviceId::from_bytes([15; 32]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverTransportBinding)
    );

    let mut value = challenge();
    value.approver_transport_binding.unsigned.iroh_endpoint_id =
        IrohEndpointId::from_bytes([15; 32]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverTransportBinding)
    );

    let mut value = challenge();
    value
        .approver_transport_binding
        .unsigned
        .addressing_generation = 1;
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverTransportBinding)
    );
}

#[test]
fn approver_current_route_binding_rejects_invalid_route_shape() {
    let mut value = challenge();
    value.approver_transport_binding.unsigned.direct_addresses =
        BoundedVec::new(vec![direct("")]).unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverTransportBinding)
    );

    let mut value = challenge();
    value.approver_transport_binding.unsigned.direct_addresses =
        BoundedVec::new(vec![direct("10.0.0.9:4040"), direct("10.0.0.8:4040")]).unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverTransportBinding)
    );

    let mut value = challenge();
    value.approver_transport_binding.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverTransportBinding)
    );
}

#[test]
fn pairing_confirmation_round_trips_with_redacted_debug() {
    let value = confirmation();
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<PairingConfirmation>(&encoded).unwrap(),
        value
    );
    assert!(encoded.len() <= PAIRING_CONFIRMATION_BYTES);

    let debug = format!("{value:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("15, 15"));
    assert!(!debug.contains("16, 16"));
    assert_eq!(
        format!(
            "{:?}",
            PairingConfirmationCiphertext::from_bytes([0xab; 48])
        ),
        "PairingConfirmationCiphertext([REDACTED])"
    );
}

#[test]
fn pairing_confirmation_rejects_zero_fields_and_bytes_above_cap() {
    let mut value = confirmation();
    value.encapsulation = HpkeEncapsulation::from_bytes([0; 32]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ZeroConfirmationEncapsulation)
    );

    let mut value = confirmation();
    value.ciphertext = PairingConfirmationCiphertext::from_bytes([0; 48]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ZeroConfirmationCiphertext)
    );

    assert_eq!(PairingConfirmation::MAX_BODY_BYTES, 96);
    assert_eq!(PairingConfirmationCiphertext::BYTE_LEN, 48);
    let oversized = vec![0; PAIRING_CONFIRMATION_BYTES + 1];
    assert!(matches!(
        decode_canonical_body::<PairingConfirmation>(&oversized),
        Err(CanonicalWireError::BodyTooLarge {
            body_name: "pairing-confirmation-v1",
            actual: 97,
            max: 96,
        })
    ));

    let mut completion = completion();
    completion.initiator_confirmation_digest = PairingConfirmationDigest::from_bytes([0; 32]);
    assert_eq!(
        completion.validate_shape(),
        Err(PairingShapeError::ZeroConfirmationDigest)
    );
    assert_eq!(PairingCompletion::MAX_BODY_BYTES, PAIRING_COMPLETION_BYTES);

    assert_eq!(PairingConfirmationRole::APPROVER.code(), 1);
    assert_eq!(PairingConfirmationRole::INITIATOR.code(), 2);
    assert!(PairingConfirmationRole::from_code(0).is_err());
    assert!(PairingConfirmationRole::from_code(3).is_err());
}

#[test]
fn pairing_exchange_carriers_bind_kind_session_and_expiry() {
    let transcript = transcript();
    let confirmation = confirmation();
    let transcript_body = PairingBody::from_pre_authorization(&transcript).unwrap();
    assert_eq!(
        transcript_body.decode_pre_authorization().unwrap(),
        transcript
    );
    assert_eq!(
        transcript_body.decode_confirmation_for(&transcript),
        Err(PairingControlError::UnexpectedKind)
    );

    let confirmation_body = PairingBody::from_confirmation(&transcript, &confirmation).unwrap();
    assert_eq!(
        confirmation_body
            .decode_confirmation_for(&transcript)
            .unwrap(),
        confirmation
    );
    assert_eq!(
        confirmation_body.decode_pre_authorization(),
        Err(PairingControlError::UnexpectedKind)
    );

    let completion_body = PairingBody::from_completion(&transcript, &confirmation).unwrap();
    let completion = completion_body
        .decode_completion_for(&transcript, &confirmation)
        .unwrap();
    assert_eq!(completion.session_id, transcript.offer.session_id);
    let mut different_confirmation = confirmation.clone();
    different_confirmation.role = PairingConfirmationRole::INITIATOR;
    assert_eq!(
        completion_body.decode_completion_for(&transcript, &different_confirmation),
        Err(PairingControlError::ConfirmationDigestMismatch)
    );

    let mut wrong_session = confirmation_body.clone();
    wrong_session.session_id = PairingSessionId::from_bytes([90; 16]);
    assert_eq!(
        wrong_session.decode_confirmation_for(&transcript),
        Err(PairingControlError::SessionMismatch)
    );
    let mut wrong_expiry = confirmation_body;
    wrong_expiry.expires_at_ms += 1;
    assert_eq!(
        wrong_expiry.decode_confirmation_for(&transcript),
        Err(PairingControlError::ExpiryMismatch)
    );

    let request_body = PairingBody::from_authorization_request(&transcript).unwrap();
    let request = request_body
        .decode_authorization_request_for(&transcript)
        .unwrap();
    assert_eq!(
        request,
        PairingAuthorizationRequest::for_transcript(&transcript).unwrap()
    );
    assert_eq!(
        request_body.decode_authorization_request().unwrap(),
        request
    );
    let mut wrong_session = request_body.clone();
    wrong_session.session_id = PairingSessionId::from_bytes([92; 16]);
    assert_eq!(
        wrong_session.decode_authorization_request(),
        Err(PairingControlError::SessionMismatch)
    );
    let mut wrong_expiry = request_body.clone();
    wrong_expiry.expires_at_ms += 1;
    assert_eq!(
        wrong_expiry.decode_authorization_request(),
        Err(PairingControlError::ExpiryMismatch)
    );
    let mut wrong_kind = request_body.clone();
    wrong_kind.control_kind = PairingCarrierKind::AUTHORIZATION_PROPOSAL;
    assert_eq!(
        wrong_kind.decode_authorization_request(),
        Err(PairingControlError::UnexpectedKind)
    );
    let mut changed_request = request.clone();
    changed_request.transcript_digest = PairingTranscriptDigest::from_bytes([93; 32]);
    assert_eq!(
        changed_request.validate_for_transcript(&transcript),
        Err(PairingShapeError::AuthorizationTranscriptMismatch)
    );

    let proposal = authorization_proposal();
    let proposal_body = PairingBody::from_authorization_proposal(&transcript, &proposal).unwrap();
    assert_eq!(
        proposal_body
            .decode_authorization_proposal_for(&transcript)
            .unwrap(),
        proposal
    );
    assert_eq!(
        proposal_body.decode_authorization_request(),
        Err(PairingControlError::UnexpectedKind)
    );
    assert_eq!(
        request_body.decode_authorization_proposal_for(&transcript),
        Err(PairingControlError::UnexpectedKind)
    );
    assert_eq!(
        PairingBody::from_authorization_proposal_for_request(&request, &proposal)
            .unwrap()
            .decode_authorization_proposal_for(&transcript)
            .unwrap(),
        proposal
    );
}

#[test]
fn authorization_proposal_binds_exact_transcript_and_transport() {
    let transcript = transcript();
    let proposal = authorization_proposal();
    proposal.validate_for_transcript(&transcript).unwrap();

    let encoded = encode_canonical_body(&proposal).unwrap();
    assert!(encoded.len() <= PAIRING_AUTHORIZATION_PROPOSAL_BYTES);
    assert_eq!(
        decode_canonical_body::<PairingAuthorizationProposal>(&encoded).unwrap(),
        proposal
    );

    let mut changed = proposal.clone();
    changed.initial_transport_binding.unsigned.iroh_endpoint_id =
        IrohEndpointId::from_bytes([90; 32]);
    assert_eq!(
        changed.validate_for_transcript(&transcript),
        Err(PairingShapeError::AuthorizationTranscriptMismatch)
    );

    let mut changed = proposal.clone();
    changed.transcript_digest = PairingTranscriptDigest::from_bytes([91; 32]);
    assert_eq!(
        changed.validate_for_transcript(&transcript),
        Err(PairingShapeError::AuthorizationTranscriptMismatch)
    );

    let mut changed = proposal;
    changed.initial_transport_binding.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        changed.validate_shape(),
        Err(PairingShapeError::InvalidAuthorizationBinding)
    );
}

#[test]
fn pairing_shapes_fail_closed() {
    let mut value = offer();
    value.session_id = PairingSessionId::from_bytes([0; 16]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ZeroSessionId)
    );

    let mut value = offer();
    value.expires_at_ms = 0;
    assert_eq!(value.validate_shape(), Err(PairingShapeError::ZeroExpiry));

    let mut value = offer();
    value.proposed_device_generation = 0;
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ZeroDeviceGeneration)
    );

    let mut value = offer();
    value.direct_addresses = PairingDirectAddresses::new(Vec::new()).unwrap();
    value.relay_urls = PairingRelayUrls::new(Vec::new()).unwrap();
    assert_eq!(value.validate_shape(), Err(PairingShapeError::MissingRoute));

    let mut value = offer();
    value.direct_addresses = PairingDirectAddresses::new(vec![direct("")]).unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidDirectAddresses)
    );

    let mut value = offer();
    value.direct_addresses = PairingDirectAddresses::new(vec![direct("127.0.0.1:04040")]).unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidDirectAddresses)
    );

    let mut value = offer();
    value.relay_urls = PairingRelayUrls::new(vec![relay("https://relay.example")]).unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidRelayUrls)
    );

    let zero_secret = PairingQrPayload {
        version: WireVersion::new(),
        offer: offer(),
        session_secret: PairingSessionSecret::from_bytes([0; 32]),
    };
    assert_eq!(
        zero_secret.validate_shape(),
        Err(PairingShapeError::ZeroSessionSecret)
    );

    let mut value = challenge();
    value.requested_account_id = AccountId::from_bytes([15; 32]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ApproverManifestMismatch)
    );

    let mut value = challenge();
    value.approver_encryption_public_key = X25519PublicKey::from_bytes([15; 32]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ApproverDeviceBindingMismatch)
    );

    let mut value = challenge();
    value.manifest_governance_proof = ManifestProofBytes::new(vec![0xff]).unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverManifestProof)
    );

    let mut value = transcript();
    value.challenge.session_id = PairingSessionId::from_bytes([15; 16]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::TranscriptSessionMismatch)
    );

    let mut values = [transcript(), transcript(), transcript(), transcript()];
    values[0].offer.initiator_device_id = DeviceId::from_bytes([9; 32]);
    values[1].offer.signing_public_key = Ed25519PublicKey::from_bytes([10; 32]);
    values[2].offer.encryption_public_key = X25519PublicKey::from_bytes([11; 32]);
    values[3].offer.initiator_endpoint_id = IrohEndpointId::from_bytes([8; 32]);
    for value in values {
        assert_eq!(
            value.validate_shape(),
            Err(PairingShapeError::TranscriptActiveDeviceReuse)
        );
    }
}

#[test]
fn pairing_limits_and_secret_ownership_are_explicit() {
    assert_eq!(PAIRING_SESSION_CONTROL_TTL_MS, 300_000);
    assert_eq!(PAIRING_DIRECT_ADDRESSES, 1);
    assert_eq!(PAIRING_RELAY_URLS, 1);
    assert_eq!(PAIRING_SESSION_SECRET_BYTES, 32);
    assert_eq!(PAIRING_SESSION_OFFER_BYTES, 992);
    assert_eq!(PAIRING_QR_PAYLOAD_BYTES, 1_024);
    assert_eq!(PAIRING_APPROVER_CHALLENGE_BYTES, 70_144);
    assert_eq!(PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES, 71_152);
    assert!(
        std::hint::black_box(PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES)
            < DEVICE_SYNC_CONTROL_BODY_BYTES
    );
    assert_eq!(PAIRING_CONFIRMATION_BYTES, 96);
    assert_eq!(PAIRING_COMPLETION_BYTES, 64);
    assert_eq!(PAIRING_AUTHORIZATION_REQUEST_BYTES, 64);
    assert_eq!(PAIRING_AUTHORIZATION_PROPOSAL_BYTES, 8_192);
    assert_eq!(PAIRING_QR_ZBASE32_CHARS, 1_639);
    assert_eq!(PAIRING_QR_VISIBLE_CHARS, 1_647);
    assert!(
        PairingDirectAddresses::new(vec![direct("127.0.0.1:1"), direct("127.0.0.1:2")]).is_err()
    );

    fn requires_zeroize_on_drop<T: ZeroizeOnDrop>() {}
    requires_zeroize_on_drop::<PairingSessionSecret>();
    assert_eq!(
        format!("{:?}", PairingSessionSecret::from_bytes([0xab; 32])),
        "PairingSessionSecret([REDACTED])"
    );
}

#[test]
fn maximum_canonical_route_shape_fits_qr_text_budget() {
    let mut value = offer();
    value.direct_addresses = PairingDirectAddresses::new(vec![direct(
        "[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]:65535",
    )])
    .unwrap();
    let host = format!(
        "{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(61)
    );
    value.relay_urls = PairingRelayUrls::new(vec![relay(&format!("https://{host}/"))]).unwrap();
    value.validate_shape().unwrap();

    let qr = PairingQrPayload {
        version: WireVersion::new(),
        offer: value,
        session_secret: PairingSessionSecret::from_bytes([0xab; 32]),
    };
    let encoded = encode_canonical_body(&qr).unwrap();
    let zbase32_chars = encoded.len().saturating_mul(8).div_ceil(5);
    assert!(encoded.len() <= PAIRING_QR_PAYLOAD_BYTES);
    assert!(zbase32_chars <= PAIRING_QR_ZBASE32_CHARS);
    assert!("hubpair:".len() + zbase32_chars <= PAIRING_QR_VISIBLE_CHARS);
}

#[test]
fn maximum_current_route_binding_fits_challenge_budget() {
    let mut value = challenge();
    value.approver_transport_binding.unsigned.direct_addresses = BoundedVec::new(
        (0..ENDPOINT_DIRECT_ADDRESSES)
            .map(|index| {
                direct(&format!(
                    "[ffff:ffff:ffff:ffff:ffff:ffff:ffff:{:04x}]:65535",
                    0xfff0 + index
                ))
            })
            .collect(),
    )
    .unwrap();
    value.approver_transport_binding.unsigned.relay_urls = BoundedVec::new(
        (0..RELAY_URLS)
            .map(|index| {
                let host = format!(
                    "{index}{}.{}.{}.{}",
                    "a".repeat(62),
                    "b".repeat(63),
                    "c".repeat(63),
                    "d".repeat(61)
                );
                relay(&format!("https://{host}/"))
            })
            .collect(),
    )
    .unwrap();
    value.validate_shape().unwrap();

    let binding_bytes = encode_canonical_body(&value.approver_transport_binding).unwrap();
    assert!(MANIFEST_PROOF_BYTES + binding_bytes.len() + 256 <= PAIRING_APPROVER_CHALLENGE_BYTES);
    assert!(encode_canonical_body(&value).unwrap().len() <= PAIRING_APPROVER_CHALLENGE_BYTES);
}

#[test]
fn checked_in_pairing_vectors_are_exact() {
    let expected = parse_vectors(GOLDEN);
    let actual = vectors();
    assert_eq!(expected.len(), actual.len());
    for (name, bytes) in actual {
        assert_eq!(
            expected.get(name).unwrap(),
            &bytes,
            "vector changed: {name}"
        );
    }
}

#[test]
#[ignore = "manual pairing fixture regeneration"]
fn print_pairing_vectors() {
    let mut output = String::from("# Hub pairing public body vectors.\n");
    for (name, bytes) in vectors() {
        write!(output, "{name}=").unwrap();
        for byte in bytes {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
}

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("session-offer", encode_canonical_body(&offer()).unwrap()),
        ("qr-payload", encode_canonical_body(&qr_payload()).unwrap()),
        (
            "approver-challenge",
            encode_canonical_body(&challenge()).unwrap(),
        ),
        (
            "pre-authorization-transcript",
            encode_canonical_body(&transcript()).unwrap(),
        ),
        (
            "confirmation",
            encode_canonical_body(&confirmation()).unwrap(),
        ),
        ("completion", encode_canonical_body(&completion()).unwrap()),
        (
            "authorization-request",
            encode_canonical_body(&authorization_request()).unwrap(),
        ),
        (
            "authorization-proposal",
            encode_canonical_body(&authorization_proposal()).unwrap(),
        ),
        (
            "session-ttl-ms",
            PAIRING_SESSION_CONTROL_TTL_MS.to_be_bytes().to_vec(),
        ),
    ]
}

fn offer() -> PairingSessionOffer {
    PairingSessionOffer {
        version: WireVersion::new(),
        mode: PairingMode::QR,
        session_id: PairingSessionId::from_bytes([1; 16]),
        expires_at_ms: 300_001,
        initiator_endpoint_id: IrohEndpointId::from_bytes([2; 32]),
        initiator_device_id: DeviceId::from_bytes([3; 32]),
        proposed_device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes([4; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([5; 32]),
        direct_addresses: PairingDirectAddresses::new(vec![direct("127.0.0.1:4040")]).unwrap(),
        relay_urls: PairingRelayUrls::new(vec![relay("https://relay.example/")]).unwrap(),
        initiator_nonce: PairingNonce::from_bytes([6; 32]),
    }
}

fn qr_payload() -> PairingQrPayload {
    PairingQrPayload {
        version: WireVersion::new(),
        offer: offer(),
        session_secret: PairingSessionSecret::from_bytes([0xab; 32]),
    }
}

fn challenge() -> PairingApproverChallenge {
    let account_id = AccountId::from_bytes([7; 32]);
    let device_id = DeviceId::from_bytes([9; 32]);
    let endpoint_id = IrohEndpointId::from_bytes([8; 32]);
    let encryption_public_key = X25519PublicKey::from_bytes([11; 32]);
    let transport_binding = TransportBinding {
        version: WireVersion::new(),
        unsigned: TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id,
            device_generation: 1,
            iroh_endpoint_id: endpoint_id,
            addressing_generation: 2,
            direct_addresses: BoundedVec::new(Vec::new()).unwrap(),
            relay_urls: BoundedVec::new(Vec::new()).unwrap(),
        },
        device_signature: Ed25519Signature::from_bytes([12; 64]),
    };
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: BoundedVec::new(Vec::new()).unwrap(),
        active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
            device_id,
            device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([10; 32]),
            encryption_public_key,
            transport_binding,
        }])
        .unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([13; 32]),
    };
    let manifest_id = derive_manifest_id(&id_body).unwrap();
    let proof = ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: DeviceManifest {
            version: WireVersion::new(),
            manifest_id,
            id_body,
        },
        governance_operations: BoundedVec::new(Vec::new()).unwrap(),
        checkpoint: None,
    };

    PairingApproverChallenge {
        version: WireVersion::new(),
        mode: PairingMode::QR,
        session_id: PairingSessionId::from_bytes([1; 16]),
        requested_account_id: account_id,
        approver_endpoint_id: endpoint_id,
        approver_device_id: device_id,
        approver_device_generation: 1,
        approver_manifest_id: manifest_id,
        approver_encryption_public_key: encryption_public_key,
        approver_transport_binding: TransportBinding {
            version: WireVersion::new(),
            unsigned: TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id,
                device_id,
                device_generation: 1,
                iroh_endpoint_id: endpoint_id,
                addressing_generation: 3,
                direct_addresses: BoundedVec::new(vec![direct("10.0.0.9:4040")]).unwrap(),
                relay_urls: BoundedVec::new(vec![relay("https://current-relay.example/")]).unwrap(),
            },
            device_signature: Ed25519Signature::from_bytes([18; 64]),
        },
        approver_nonce: PairingNonce::from_bytes([14; 32]),
        manifest_governance_proof: ManifestProofBytes::new(encode_canonical_body(&proof).unwrap())
            .unwrap(),
    }
}

fn transcript() -> PairingPreAuthorizationTranscript {
    PairingPreAuthorizationTranscript {
        version: WireVersion::new(),
        offer: offer(),
        challenge: challenge(),
    }
}

fn confirmation() -> PairingConfirmation {
    PairingConfirmation {
        version: WireVersion::new(),
        role: PairingConfirmationRole::APPROVER,
        encapsulation: HpkeEncapsulation::from_bytes([15; 32]),
        ciphertext: PairingConfirmationCiphertext::from_bytes([16; 48]),
    }
}

fn completion() -> PairingCompletion {
    PairingCompletion::for_confirmation(PairingSessionId::from_bytes([1; 16]), &confirmation())
        .unwrap()
}

fn authorization_proposal() -> PairingAuthorizationProposal {
    let transcript = transcript();
    let offer = &transcript.offer;
    PairingAuthorizationProposal {
        version: WireVersion::new(),
        session_id: offer.session_id,
        requested_account_id: transcript.challenge.requested_account_id,
        initiator_device_id: offer.initiator_device_id,
        proposed_device_generation: offer.proposed_device_generation,
        signing_public_key: offer.signing_public_key,
        encryption_public_key: offer.encryption_public_key,
        transcript_digest: derive_pairing_transcript_digest(&transcript).unwrap(),
        initial_transport_binding: TransportBinding {
            version: WireVersion::new(),
            unsigned: TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: transcript.challenge.requested_account_id,
                device_id: offer.initiator_device_id,
                device_generation: offer.proposed_device_generation,
                iroh_endpoint_id: offer.initiator_endpoint_id,
                addressing_generation: 1,
                direct_addresses: BoundedVec::new(offer.direct_addresses.clone().into_inner())
                    .unwrap(),
                relay_urls: BoundedVec::new(offer.relay_urls.clone().into_inner()).unwrap(),
            },
            device_signature: Ed25519Signature::from_bytes([17; 64]),
        },
    }
}

fn authorization_request() -> PairingAuthorizationRequest {
    PairingAuthorizationRequest::for_transcript(&transcript()).unwrap()
}

fn direct(value: &str) -> BoundedString<DIRECT_ADDRESS_STRING_BYTES> {
    BoundedString::new(value.to_owned()).unwrap()
}

fn relay(value: &str) -> BoundedString<RELAY_URL_BYTES> {
    BoundedString::new(value.to_owned()).unwrap()
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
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
