//! T49 comparison bodies: canonical round trips, critical kinds, and frame binding.
use super::{region_growth::region, transcript};
use hub_core::{
    codec::{CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body},
    control::PairingBody,
    ids::PairingSessionId,
    limits::{
        PAIRING_COMPARISON_COMMIT_BYTES, PAIRING_COMPARISON_CONFIRM_BYTES,
        PAIRING_COMPARISON_PENDING_BYTES, PAIRING_COMPARISON_REVEAL_BYTES,
    },
    pairing::{
        PairingComparisonCommit, PairingComparisonConfirm, PairingComparisonPending,
        PairingComparisonReveal, PairingPreAuthorizationTranscript,
        derive_pairing_transcript_digest,
    },
    wire::{
        PairingCarrierKind, PairingComparisonCommitment, PairingComparisonTag,
        PairingConfirmationRole, PairingNonce, PairingTranscriptDigest, WireVersion,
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
