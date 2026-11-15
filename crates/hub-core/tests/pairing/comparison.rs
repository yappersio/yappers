//! T49 comparison bodies: canonical round trips, critical kinds, and frame binding.
use super::{region_growth::region, transcript};
use hub_core::{
    bounded::BoundedString,
    codec::{
        CanonicalBody, CanonicalBytes, CanonicalWireError, UnknownPart, decode_canonical_body,
    },
    control::PairingBody,
    domain::ProfileDisplayName,
    ids::{AccountId, DeviceId, ManifestId, PairingSessionId},
    limits::{
        ABOUT_STATUS_BYTES, DISPLAY_NAME_BYTES, MAX_JS_SAFE_INTEGER,
        PAIRING_COMPARISON_COMMIT_BYTES, PAIRING_COMPARISON_CONFIRM_BYTES,
        PAIRING_COMPARISON_PENDING_BYTES, PAIRING_COMPARISON_REVEAL_BYTES, PROFILE_CARD_BYTES,
        PROFILE_EXTENSION_BYTES,
    },
    pairing::{
        PairingComparisonCommit, PairingComparisonConfirm, PairingComparisonPending,
        PairingComparisonReveal, PairingPreAuthorizationTranscript,
        derive_pairing_transcript_digest,
    },
    profile_card::{ProfileCard, ProfileCardUnsigned},
    wire::{
        Ed25519PublicKey, Ed25519Signature, PairingCarrierKind, PairingComparisonCommitment,
        PairingComparisonTag, PairingConfirmationRole, PairingNonce, PairingTranscriptDigest,
        WireVersion,
    },
};

fn commit(transcript: &PairingPreAuthorizationTranscript) -> PairingComparisonCommit {
    PairingComparisonCommit {
        version: WireVersion::new(),
        session_id: transcript.offer.session_id,
        transcript_digest: derive_pairing_transcript_digest(transcript).unwrap(),
        commitment: PairingComparisonCommitment::from_bytes([7; 32]),
        approver_profile: None,
        ext: Default::default(),
    }
}

fn reveal(
    transcript: &PairingPreAuthorizationTranscript,
    role: PairingConfirmationRole,
) -> PairingComparisonReveal {
    PairingComparisonReveal {
        version: WireVersion::new(),
        session_id: transcript.offer.session_id,
        transcript_digest: derive_pairing_transcript_digest(transcript).unwrap(),
        role,
        nonce: PairingNonce::from_bytes([8; 32]),
        ext: Default::default(),
    }
}

fn confirm(
    transcript: &PairingPreAuthorizationTranscript,
    role: PairingConfirmationRole,
) -> PairingComparisonConfirm {
    PairingComparisonConfirm {
        version: WireVersion::new(),
        session_id: transcript.offer.session_id,
        transcript_digest: derive_pairing_transcript_digest(transcript).unwrap(),
        role,
        tag: PairingComparisonTag::from_bytes([9; 32]),
        ext: Default::default(),
    }
}

fn pending(transcript: &PairingPreAuthorizationTranscript) -> PairingComparisonPending {
    PairingComparisonPending {
        version: WireVersion::new(),
        session_id: transcript.offer.session_id,
        transcript_digest: derive_pairing_transcript_digest(transcript).unwrap(),
        ext: Default::default(),
    }
}

fn ext_at_max<T: CanonicalBody>() -> Vec<u8> {
    (0..=T::MAX_EXTENSION_BYTES)
        .map(|size| region(60_000, size))
        .find(|tail| tail.len() == T::MAX_EXTENSION_BYTES)
        .unwrap()
}

fn round_trip_at_max<T: CanonicalBody>(value: &T) {
    let base = hub_core::codec::encode_canonical_body(value).unwrap();
    let extended = [base.as_slice(), ext_at_max::<T>().as_slice()].concat();
    assert!(extended.len() <= T::MAX_BODY_BYTES);
    let read = decode_canonical_body::<T>(&extended).unwrap();
    assert_eq!(
        hub_core::codec::encode_canonical_body(&read).unwrap(),
        extended
    );
}

#[test]
fn comparison_bodies_round_trip_at_their_maximum_size() {
    let transcript = transcript();
    round_trip_at_max(&commit(&transcript));
    round_trip_at_max(&reveal(&transcript, PairingConfirmationRole::INITIATOR));
    round_trip_at_max(&confirm(&transcript, PairingConfirmationRole::APPROVER));
    round_trip_at_max(&pending(&transcript));
}

/// A profile card with every field at its bound, including a full extension region.
fn maximal_profile_card() -> ProfileCard {
    let full_extension = (0..=PROFILE_EXTENSION_BYTES)
        .map(|size| region(60_000, size))
        .find(|bytes| bytes.len() == PROFILE_EXTENSION_BYTES)
        .unwrap();
    ProfileCard {
        version: WireVersion::new(),
        device_signature: Ed25519Signature::from_bytes([5; 64]),
        unsigned: ProfileCardUnsigned {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            manifest_id: ManifestId::from_bytes([2; 32]),
            manifest_generation: u32::MAX,
            signer_device_id: DeviceId::from_bytes([3; 32]),
            signer_device_generation: u32::MAX,
            signer_public_key: Ed25519PublicKey::from_bytes([4; 32]),
            profile_revision: MAX_JS_SAFE_INTEGER,
            display_name: ProfileDisplayName::new("d".repeat(DISPLAY_NAME_BYTES)).unwrap(),
            about: Some(BoundedString::new("a".repeat(ABOUT_STATUS_BYTES)).unwrap()),
            status: Some(BoundedString::new("s".repeat(ABOUT_STATUS_BYTES)).unwrap()),
            issued_at_ms: u64::MAX,
            ext: postcard::from_bytes(&full_extension).unwrap(),
        },
    }
}

#[test]
fn the_pairing_comparison_commit_bound_holds_its_maximal_body() {
    let transcript = transcript();
    let card_bytes = hub_core::codec::encode_canonical_body(&maximal_profile_card()).unwrap();
    assert_eq!(card_bytes.len(), PROFILE_CARD_BYTES);

    let mut maximal = commit(&transcript);
    maximal.approver_profile = Some(CanonicalBytes::from_bytes(card_bytes.clone()).unwrap());
    maximal.ext = postcard::from_bytes(&ext_at_max::<PairingComparisonCommit>()).unwrap();

    let encoded = hub_core::codec::encode_canonical_body(&maximal).unwrap();
    assert!(encoded.len() <= PAIRING_COMPARISON_COMMIT_BYTES);

    // The profile card is the commit's largest variable field, so a card
    // body one byte over its own bound is refused at the child boundary and
    // no commit can carry it.
    let mut oversized = card_bytes;
    oversized.push(0);
    assert!(matches!(
        CanonicalBytes::<ProfileCard, PROFILE_CARD_BYTES>::from_bytes(oversized),
        Err(CanonicalWireError::BodyTooLarge {
            body_name: "profile-card-v1",
            actual,
            max,
        }) if actual == PROFILE_CARD_BYTES + 1 && max == PROFILE_CARD_BYTES
    ));
}

#[test]
fn comparison_kinds_are_odd_and_unknown_to_a_reader_without_them() {
    for kind in [
        PairingCarrierKind::COMPARISON_COMMIT,
        PairingCarrierKind::COMPARISON_REVEAL,
        PairingCarrierKind::COMPARISON_CONFIRM,
        PairingCarrierKind::COMPARISON_PENDING,
    ] {
        assert_eq!(kind.code() % 2, 1);
        assert!(kind.is_known());
    }
    // The silent even slots stay unassigned and read as an unknown carrier kind.
    for code in [14_u16, 16, 18, 20] {
        assert!(!PairingCarrierKind::RESERVED.contains(&code));
        assert_eq!(PairingCarrierKind::from_code(code).unwrap().code(), code);
    }
}

#[test]
fn comparison_body_with_an_unknown_critical_ext_field_is_unknown() {
    let transcript = transcript();
    let bytes = hub_core::codec::encode_canonical_body(&commit(&transcript)).unwrap();
    let critical = [bytes.as_slice(), region(60_001, 1).as_slice()].concat();
    assert!(matches!(
        decode_canonical_body::<PairingComparisonCommit>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(
            60_001
        )))
    ));
}

#[test]
fn comparison_frame_for_another_session_digest_or_role_is_refused() {
    let transcript = transcript();
    let mut other_transcript = transcript.clone();
    other_transcript.offer.initiator_nonce = PairingNonce::from_bytes([44; 32]);

    let proper = reveal(&transcript, PairingConfirmationRole::INITIATOR);
    let frame = PairingBody::from_comparison_reveal(&transcript, &proper).unwrap();
    assert!(matches!(
        frame.decode_comparison_reveal_for(&other_transcript, PairingConfirmationRole::INITIATOR),
        Err(hub_core::control::PairingControlError::InvalidPayload)
    ));

    let mut wrong_role = proper.clone();
    wrong_role.role = PairingConfirmationRole::APPROVER;
    let frame = PairingBody::from_comparison_reveal(&transcript, &wrong_role).unwrap();
    assert!(matches!(
        frame.decode_comparison_reveal_for(&transcript, PairingConfirmationRole::INITIATOR),
        Err(hub_core::control::PairingControlError::InvalidPayload)
    ));

    let mut wrong_session = proper.clone();
    wrong_session.session_id = PairingSessionId::from_bytes([45; 16]);
    let frame = PairingBody::from_comparison_reveal(&transcript, &wrong_session).unwrap();
    assert!(matches!(
        frame.decode_comparison_reveal_for(&transcript, PairingConfirmationRole::INITIATOR),
        Err(hub_core::control::PairingControlError::InvalidPayload)
    ));

    let mut wrong_digest = proper;
    wrong_digest.transcript_digest = PairingTranscriptDigest::from_bytes([46; 32]);
    let frame = PairingBody::from_comparison_reveal(&transcript, &wrong_digest).unwrap();
    assert!(matches!(
        frame.decode_comparison_reveal_for(&transcript, PairingConfirmationRole::INITIATOR),
        Err(hub_core::control::PairingControlError::InvalidPayload)
    ));

    let confirm = confirm(&transcript, PairingConfirmationRole::INITIATOR);
    let frame = PairingBody::from_comparison_confirm(&transcript, &confirm).unwrap();
    assert!(matches!(
        frame.decode_comparison_confirm_for(&transcript, PairingConfirmationRole::APPROVER),
        Err(hub_core::control::PairingControlError::InvalidPayload)
    ));
    assert!(matches!(
        frame.decode_comparison_confirm_for(&other_transcript, PairingConfirmationRole::INITIATOR),
        Err(hub_core::control::PairingControlError::InvalidPayload)
    ));
}

#[test]
fn comparison_body_limits_are_the_documented_values() {
    assert_eq!(
        PAIRING_COMPARISON_COMMIT_BYTES,
        84 + hub_core::limits::PROFILE_CARD_BYTES + hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        PairingComparisonCommit::MAX_BODY_BYTES,
        PAIRING_COMPARISON_COMMIT_BYTES
    );
    assert_eq!(
        PairingComparisonReveal::MAX_BODY_BYTES,
        PAIRING_COMPARISON_REVEAL_BYTES
    );
    assert_eq!(
        PairingComparisonConfirm::MAX_BODY_BYTES,
        PAIRING_COMPARISON_CONFIRM_BYTES
    );
    assert_eq!(
        PairingComparisonPending::MAX_BODY_BYTES,
        PAIRING_COMPARISON_PENDING_BYTES
    );
}
