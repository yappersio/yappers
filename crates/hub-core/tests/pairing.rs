#[path = "pairing/comparison.rs"]
mod comparison;
#[path = "pairing/invitation.rs"]
mod invitation;
#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body},
    control::{PairingBody, PairingControlError},
    governance::{
        DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceUnsigned,
        derive_governance_op_id,
    },
    ids::{AccountId, DeviceId, IrohEndpointId, PairingSessionId},
    limits::{
        DEVICE_SYNC_CONTROL_BODY_BYTES, DIRECT_ADDRESS_STRING_BYTES, ENDPOINT_DIRECT_ADDRESSES,
        MANIFEST_PROOF_BYTES, PAIRING_APPROVER_CHALLENGE_BYTES,
        PAIRING_AUTHORIZATION_PROPOSAL_BYTES, PAIRING_AUTHORIZATION_REQUEST_BYTES,
        PAIRING_COMPLETION_BYTES, PAIRING_CONFIRMATION_BYTES, PAIRING_DIRECT_ADDRESSES,
        PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES,
        PAIRING_QR_PAYLOAD_BYTES, PAIRING_QR_VISIBLE_CHARS, PAIRING_QR_ZBASE32_CHARS,
        PAIRING_RELAY_URLS, PAIRING_SESSION_CONTROL_TTL_MS, PAIRING_SESSION_OFFER_BYTES,
        RELAY_URL_BYTES, RELAY_URLS,
    },
    manifest::{
        ActiveDeviceEntry, DeviceManifest, DeviceRouteDirectAddresses, DeviceRouteEnvelope,
        DeviceRouteHintMode, DeviceRouteUnsigned, DirectRouteAddress, ManifestGovernanceProof,
        ManifestIdBody, ManifestProofBytes, RelayUrls, derive_manifest_id,
    },
    manifest_authority::{
        ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
        ManifestAuthorityCommitment, ManifestAuthorityPage, ManifestAuthorityPageEnvelopes,
        ManifestAuthoritySubject, derive_manifest_authority_binding_id,
    },
    pairing::{
        PAIRING_SESSION_SECRET_BYTES, PairingApproverChallenge, PairingAuthorizationProposal,
        PairingAuthorizationRequest, PairingCompletion, PairingConfirmation,
        PairingDirectAddresses, PairingInvitation, PairingInvitationAccepted,
        PairingInvitationOffer, PairingPreAuthorizationTranscript, PairingQrPayload,
        PairingRelayUrls, PairingSessionOffer, PairingSessionSecret, PairingShapeError,
        PairingStableDeviceProof, PairingStableDeviceProofUnsigned,
        derive_pairing_offer_digest, derive_pairing_transcript_digest,
    },
    pairing_code::encode_pairing_invitation,
    wire::{
        Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, HpkeEncapsulation,
        PairingCarrierKind, PairingConfirmationCiphertext, PairingConfirmationDigest,
        PairingConfirmationRole, PairingMode, PairingNonce, PairingTranscriptDigest,
        WireVersion, X25519PublicKey,
    },
};
use zeroize::ZeroizeOnDrop;

#[path = "pairing/target_binding.rs"]
mod target_binding;
#[path = "pairing/targets.rs"]
mod target_vectors;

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
    value.approver_route.as_mut().unwrap().unsigned.device_id = DeviceId::from_bytes([15; 32]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverDeviceRouteEnvelope)
    );

    let mut value = challenge();
    value.approver_endpoint_id = IrohEndpointId::from_bytes([15; 32]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ApproverDeviceBindingMismatch)
    );

    let mut value = challenge();
    value
        .approver_route
        .as_mut()
        .unwrap()
        .unsigned
        .route_generation = 0;
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverDeviceRouteEnvelope)
    );
}

#[test]
fn approver_current_route_binding_rejects_invalid_route_shape() {
    let mut value = challenge();
    value.approver_route.as_mut().unwrap().unsigned.hint_mode = DeviceRouteHintMode::DIRECT_ONLY;
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverDeviceRouteEnvelope)
    );

    let mut value = challenge();
    let route = value.approver_route.as_mut().unwrap();
    route.unsigned.hint_mode = DeviceRouteHintMode::DIRECT_ONLY;
    route.unsigned.direct_addresses = DeviceRouteDirectAddresses::new(vec![
        DirectRouteAddress::Ipv4 {
            octets: [10, 0, 0, 8],
            port: 4040,
        },
        DirectRouteAddress::Ipv4 {
            octets: [10, 0, 0, 8],
            port: 4040,
        },
    ])
    .unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverDeviceRouteEnvelope)
    );

    let mut value = challenge();
    value.approver_route.as_mut().unwrap().device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::InvalidApproverDeviceRouteEnvelope)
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

    assert_eq!(
        PairingConfirmation::MAX_BODY_BYTES,
        96 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(PairingConfirmationCiphertext::BYTE_LEN, 48);
    let oversized = vec![0; PAIRING_CONFIRMATION_BYTES + 1];
    assert!(matches!(
        decode_canonical_body::<PairingConfirmation>(&oversized),
        Err(CanonicalWireError::BodyTooLarge {
            body_name: "pairing-confirmation-v1",
            actual: 353,
            max: 352,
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
    encode_canonical_body(&confirmation_body).unwrap();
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
    encode_canonical_body(&proposal.stable_device_proof.unsigned).unwrap();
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
fn pairing_authority_pages_bind_to_the_challenge_carrier() {
    let transcript = transcript();
    let page = unrelated_authority_page();
    page.validate_shape().unwrap();
    assert_eq!(
        PairingBody::from_manifest_authority_page(&transcript, &page),
        Err(PairingControlError::InvalidPayload)
    );

    let mut wrong_commitment = page;
    wrong_commitment.binding_id = transcript.challenge.manifest_authority.binding.binding_id;
    assert_eq!(
        PairingBody::from_manifest_authority_page(&transcript, &wrong_commitment),
        Err(PairingControlError::InvalidPayload)
    );
    let body = PairingBody {
        ext: Default::default(),
        version: WireVersion::new(),
        control_kind: PairingCarrierKind::MANIFEST_AUTHORITY_PAGE,
        session_id: transcript.offer.session_id,
        expires_at_ms: transcript.offer.expires_at_ms,
        schema_version: 1,
        payload: BoundedBytes::new(encode_canonical_body(&wrong_commitment).unwrap()).unwrap(),
    };
    assert_eq!(
        body.decode_manifest_authority_page_for(&transcript),
        Err(PairingControlError::InvalidPayload)
    );
}

#[test]
fn paged_authority_requires_derived_manifest_pairing_checks() {
    let mut transcript = transcript();
    let proof_bytes = transcript
        .challenge
        .manifest_authority
        .inline_manifest_proof
        .take()
        .unwrap();
    let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice()).unwrap();
    transcript.offer.encryption_public_key = X25519PublicKey::from_bytes([11; 32]);

    // A proofless carrier only binds selectors. Authority and active-device reuse
    // are checked after the caller derives this manifest from every page.
    transcript.validate_shape().unwrap();
    assert_eq!(
        transcript.validate_for_derived_manifest(&proof.manifest.decode().unwrap()),
        Err(PairingShapeError::TranscriptActiveDeviceReuse)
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
    changed.stable_device_proof.unsigned.iroh_endpoint_id = IrohEndpointId::from_bytes([90; 32]);
    assert_eq!(
        changed.validate_for_transcript(&transcript),
        Err(hub_core::codec::CanonicalShapeError::new(
            "pairing authorization transcript mismatch"
        ))
    );

    let mut changed = proposal.clone();
    changed.transcript_digest = PairingTranscriptDigest::from_bytes([91; 32]);
    assert_eq!(
        changed.validate_for_transcript(&transcript),
        Err(hub_core::codec::CanonicalShapeError::new(
            "pairing authorization transcript mismatch"
        ))
    );

    let mut changed = proposal;
    changed.stable_device_proof.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        changed.validate_shape(),
        Err(hub_core::codec::CanonicalShapeError::new(
            "invalid pairing proposal core"
        ))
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
        ext: Default::default(),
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
    value.approver_endpoint_id = IrohEndpointId::from_bytes([15; 32]);
    assert_eq!(
        value.validate_shape(),
        Err(PairingShapeError::ApproverDeviceBindingMismatch)
    );

    let mut value = challenge();
    value.manifest_authority.inline_manifest_proof =
        Some(ManifestProofBytes::new(vec![0xff]).unwrap());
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
    assert_eq!(
        PAIRING_QR_PAYLOAD_BYTES,
        1_024 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(PAIRING_APPROVER_CHALLENGE_BYTES, 70_656);
    assert_eq!(PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES, 71_664);
    assert_eq!(
        hub_core::limits::PAIRING_RECOVERY_REQUEST_UNSIGNED_BYTES,
        79_608
    );
    assert_eq!(hub_core::limits::PAIRING_RECOVERY_REQUEST_BYTES, 79_736);
    assert!(
        std::hint::black_box(PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES)
            < DEVICE_SYNC_CONTROL_BODY_BYTES
    );
    assert_eq!(
        PAIRING_CONFIRMATION_BYTES,
        96 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        PAIRING_COMPLETION_BYTES,
        64 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        PAIRING_AUTHORIZATION_REQUEST_BYTES,
        64 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        PAIRING_AUTHORIZATION_PROPOSAL_BYTES,
        hub_core::limits::PAIRING_AUTHORIZATION_PROPOSAL_CORE_BYTES + 1_024
    );
    assert_eq!(
        hub_core::limits::PAIRING_AUTHORIZATION_PROPOSAL_CORE_BYTES,
        8_448
    );
    assert_eq!(PAIRING_QR_ZBASE32_CHARS, 2_048);
    assert_eq!(PAIRING_QR_VISIBLE_CHARS, 2_056);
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
        ext: Default::default(),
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
    let route = value.approver_route.as_mut().unwrap();
    route.unsigned.hint_mode = DeviceRouteHintMode::DIRECT_AND_RELAY;
    route.unsigned.direct_addresses = DeviceRouteDirectAddresses::new(
        (0..ENDPOINT_DIRECT_ADDRESSES)
            .map(|index| DirectRouteAddress::Ipv6 {
                octets: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, index as u8 + 1],
                port: u16::MAX,
            })
            .collect(),
    )
    .unwrap();
    route.unsigned.relay_urls = RelayUrls::new(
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

    let binding_bytes = encode_canonical_body(value.approver_route.as_ref().unwrap()).unwrap();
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
            "invitation",
            encode_canonical_body(&invitation()).unwrap(),
        ),
        (
            "invitation-code",
            encode_pairing_invitation(&invitation())
                .unwrap()
                .into_bytes(),
        ),
        (
            "invitation-offer",
            encode_canonical_body(&invitation_offer()).unwrap(),
        ),
        (
            "invitation-accepted",
            encode_canonical_body(&invitation_accepted()).unwrap(),
        ),
        (
            "invitation-offer-digest",
            derive_pairing_offer_digest(&invitation_offer().offer)
                .unwrap()
                .as_bytes()
                .to_vec(),
        ),
        (
            "invitation-transcript",
            encode_canonical_body(&invitation_transcript()).unwrap(),
        ),
        (
            "invitation-transcript-digest",
            derive_pairing_transcript_digest(&invitation_transcript())
                .unwrap()
                .as_bytes()
                .to_vec(),
        ),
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
        ext: Default::default(),
        version: WireVersion::new(),
        offer: offer(),
        session_secret: PairingSessionSecret::from_bytes([0xab; 32]),
    }
}

fn invitation() -> PairingInvitation {
    PairingInvitation {
        version: WireVersion::new(),
        mode: PairingMode::INVITATION,
        session_id: PairingSessionId::from_bytes([20; 16]),
        expires_at_ms: 300_001,
        approver_endpoint_id: IrohEndpointId::from_bytes([21; 32]),
        direct_addresses: PairingDirectAddresses::new(vec![direct("127.0.0.1:4041")]).unwrap(),
        relay_urls: PairingRelayUrls::new(vec![relay("https://relay.example/")]).unwrap(),
        session_secret: PairingSessionSecret::from_bytes([0xac; 32]),
        ext: Default::default(),
    }
}

fn invitation_offer() -> PairingInvitationOffer {
    let mut offer = offer();
    offer.mode = PairingMode::INVITATION;
    offer.session_id = invitation().session_id;
    PairingInvitationOffer {
        version: WireVersion::new(),
        offer,
        ext: Default::default(),
    }
}

fn invitation_accepted() -> PairingInvitationAccepted {
    PairingInvitationAccepted::for_offer(&invitation_offer().offer).unwrap()
}

fn invitation_transcript() -> PairingPreAuthorizationTranscript {
    let challenge = challenge_with(invitation().session_id, PairingMode::INVITATION);
    PairingPreAuthorizationTranscript {
        version: WireVersion::new(),
        offer: invitation_offer().offer,
        challenge,
    }
}

fn challenge() -> PairingApproverChallenge {
    challenge_with(PairingSessionId::from_bytes([1; 16]), PairingMode::QR)
}

fn challenge_with(
    session_id: PairingSessionId,
    mode: PairingMode,
) -> PairingApproverChallenge {
    let account_id = AccountId::from_bytes([7; 32]);
    let device_id = DeviceId::from_bytes([9; 32]);
    let endpoint_id = IrohEndpointId::from_bytes([8; 32]);
    let signing_public_key = Ed25519PublicKey::from_bytes([10; 32]);
    let encryption_public_key = X25519PublicKey::from_bytes([11; 32]);
    let authorization_payload = DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id,
        device_generation: 1,
        signing_public_key,
        encryption_public_key,
        iroh_endpoint_id: endpoint_id,
    };
    let governance_id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::AUTHORIZE,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&authorization_payload).unwrap())
            .unwrap(),
    };
    let authorization_operation = GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&governance_id_body).unwrap(),
            id_body: governance_id_body,
        },
        signature: Ed25519Signature::from_bytes([17; 64]),
    };
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: BoundedVec::new(vec![authorization_operation.unsigned.governance_op_id])
            .unwrap(),
        active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
            device_id,
            device_generation: 1,
            signing_public_key,
            encryption_public_key,
            iroh_endpoint_id: endpoint_id,
        }])
        .unwrap(),
    };
    let manifest_id = derive_manifest_id(&id_body).unwrap();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(
            &(DeviceManifest {
                version: WireVersion::new(),
                manifest_id,
                id_body,
            }),
        )
        .expect("canonical manifest fixture"),
        governance_operations: BoundedVec::new(vec![authorization_operation]).unwrap(),
        checkpoint: None,
    };

    PairingApproverChallenge {
        version: WireVersion::new(),
        mode,
        session_id,
        requested_account_id: account_id,
        approver_endpoint_id: endpoint_id,
        approver_device_id: device_id,
        approver_device_generation: 1,
        approver_manifest_id: manifest_id,
        approver_encryption_public_key: encryption_public_key,
        approver_route: Some(device_route(account_id, device_id, 1, 3, 18)),
        approver_nonce: PairingNonce::from_bytes([14; 32]),
        manifest_authority: ManifestAuthorityCarrier::inline_for_pairing(
            ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            session_id,
            device_id,
            1,
            Ed25519Signature::from_bytes([19; 64]),
        )
        .unwrap(),

        ext: Default::default(),
    }
}

fn unrelated_authority_page() -> ManifestAuthorityPage {
    let account_id = AccountId::from_bytes([40; 32]);
    let device_id = DeviceId::from_bytes([41; 32]);
    let signing_public_key = Ed25519PublicKey::from_bytes([42; 32]);
    let encryption_public_key = X25519PublicKey::from_bytes([43; 32]);
    let payload = DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id,
        device_generation: 1,
        signing_public_key,
        encryption_public_key,
        iroh_endpoint_id: IrohEndpointId::from_bytes([45; 32]),
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::AUTHORIZE,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let operation = GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([47; 64]),
    };
    let manifest_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: BoundedVec::new(vec![operation.unsigned.governance_op_id]).unwrap(),
        active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
            device_id,
            device_generation: 1,
            signing_public_key,
            encryption_public_key,
            iroh_endpoint_id: IrohEndpointId::from_bytes([45; 32]),
        }])
        .unwrap(),
    };
    let manifest = DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&manifest_body).unwrap(),
        id_body: manifest_body,
    };
    let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
        &manifest,
        std::slice::from_ref(&operation),
    )
    .unwrap();
    let binding_unsigned = ManifestAuthorityBindingUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: ManifestAuthoritySubject::Pairing(PairingSessionId::from_bytes([48; 16])),
        signer_device_id: device_id,
        signer_device_generation: 1,
        commitment,
    };
    let binding = ManifestAuthorityBinding {
        version: WireVersion::new(),
        binding_id: derive_manifest_authority_binding_id(&binding_unsigned).unwrap(),
        unsigned: binding_unsigned,
        device_signature: Ed25519Signature::from_bytes([49; 64]),
    };
    ManifestAuthorityPage {
        ext: Default::default(),
        version: WireVersion::new(),
        binding_id: binding.binding_id,
        commitment: binding.unsigned.commitment,
        page_index: 0,
        envelopes: ManifestAuthorityPageEnvelopes::new(vec![operation]).unwrap(),
        next_cursor: None,
        complete: true,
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
        ext: Default::default(),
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

fn device_route(
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    route_generation: u64,
    signature_marker: u8,
) -> DeviceRouteEnvelope {
    DeviceRouteEnvelope {
        version: WireVersion::new(),
        unsigned: DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            device_id,
            device_generation,
            route_generation,
            issued_at_ms: 1,
            expires_at_ms: 2,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        },
        device_signature: Ed25519Signature::from_bytes([signature_marker; 64]),
    }
}

fn authorization_proposal() -> PairingAuthorizationProposal {
    let transcript = transcript();
    let offer = &transcript.offer;
    PairingAuthorizationProposal {
        ext: Default::default(),
        version: WireVersion::new(),
        session_id: offer.session_id,
        requested_account_id: transcript.challenge.requested_account_id,
        initiator_device_id: offer.initiator_device_id,
        proposed_device_generation: offer.proposed_device_generation,
        signing_public_key: offer.signing_public_key,
        encryption_public_key: offer.encryption_public_key,
        transcript_digest: derive_pairing_transcript_digest(&transcript).unwrap(),
        stable_device_proof: PairingStableDeviceProof {
            version: WireVersion::new(),
            unsigned: PairingStableDeviceProofUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                session_id: offer.session_id,
                requested_account_id: transcript.challenge.requested_account_id,
                transcript_digest: derive_pairing_transcript_digest(&transcript).unwrap(),
                device_id: offer.initiator_device_id,
                device_generation: offer.proposed_device_generation,
                signing_public_key: offer.signing_public_key,
                encryption_public_key: offer.encryption_public_key,
                iroh_endpoint_id: offer.initiator_endpoint_id,
            },
            device_signature: Ed25519Signature::from_bytes([17; 64]),
        },
        initial_route: None,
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

#[test]
fn a_newer_pairing_mode_or_carrier_kind_decodes_as_unknown() {
    let unknown = |error: Result<(), CanonicalWireError>| match error {
        Err(CanonicalWireError::Unknown(hub_core::codec::UnknownPart::Kind(code))) => code,
        other => panic!("expected an unknown kind, got {other:?}"),
    };
    let mut offer = offer();
    offer.mode = PairingMode::from_code(9).unwrap();
    assert_eq!(
        offer.validate_shape(),
        Err(PairingShapeError::UnknownMode(9))
    );
    assert_eq!(
        unknown(
            decode_canonical_body::<PairingSessionOffer>(&postcard::to_allocvec(&offer).unwrap())
                .map(|_| ())
        ),
        9
    );

    let transcript = transcript();
    let mut body = PairingBody::from_pre_authorization(&transcript).unwrap();
    body.control_kind = PairingCarrierKind::from_code(99).unwrap();
    let mut bytes = postcard::to_allocvec(&body).unwrap();
    // The empty region is absent from the canonical encoding.
    assert_eq!(bytes.pop(), Some(0));
    assert_eq!(
        unknown(decode_canonical_body::<PairingBody>(&bytes).map(|_| ())),
        99
    );
    // A known kind with a broken carrier stays malformed.
    body.control_kind = PairingCarrierKind::CONFIRMATION;
    body.expires_at_ms = 0;
    let mut bytes = postcard::to_allocvec(&body).unwrap();
    assert_eq!(bytes.pop(), Some(0));
    assert!(matches!(
        decode_canonical_body::<PairingBody>(&bytes),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}
