use hub_app::{
    MAX_ACTIVE_PAIRING_SESSIONS, MAX_PAIRING_ATTEMPTS, MAX_PAIRING_SESSION_RECORDS,
    PAIRING_PROVISIONAL_CLAIM_TTL_MS, PairingAttemptOutcome, PairingClaimReservation,
    PairingClaimToken, PairingSessionRegistry, PairingSessionRegistryError,
};
use hub_core::{
    bounded::BoundedString,
    ids::{DeviceId, IrohEndpointId, PairingSessionId},
    limits::{DIRECT_ADDRESS_STRING_BYTES, PAIRING_SESSION_CONTROL_TTL_MS, RELAY_URL_BYTES},
    pairing::{
        PairingDirectAddresses, PairingQrPayload, PairingRelayUrls, PairingSessionOffer,
        PairingSessionSecret,
    },
    wire::{Ed25519PublicKey, PairingMode, PairingNonce, WireVersion, X25519PublicKey},
};

#[test]
fn local_and_observed_sessions_enforce_wall_and_monotonic_expiry() {
    let mut registry = PairingSessionRegistry::new();
    assert_eq!(
        registry.create_local(payload(1, 400_001), 100_000, 10_000),
        Err(PairingSessionRegistryError::AdvertisedTtlTooLong)
    );
    assert_eq!(
        registry.observe(payload(2, 99_999), 100_000, 10_000),
        Err(PairingSessionRegistryError::Expired)
    );
    assert_eq!(
        registry.observe(payload(3, 400_001), 100_000, 10_000),
        Err(PairingSessionRegistryError::AdvertisedTtlTooLong)
    );

    registry
        .observe(payload(4, 400_000), 100_000, 10_000)
        .unwrap();
    assert_eq!(registry.prune(100_001, 309_999), 0);
    assert_eq!(registry.prune(100_001, 310_000), 1);
    assert_eq!(
        registry.observe(payload(4, 400_000), 100_001, 310_000),
        Err(PairingSessionRegistryError::TerminalReplay)
    );
    assert_eq!(registry.active_count(), 0);
}

#[test]
fn provisional_claims_release_expire_and_close_after_attempt_budget() {
    let mut registry = PairingSessionRegistry::new();
    let session_id = session(10);
    let first = endpoint(20);
    let second = endpoint(21);
    registry.create_local(payload(10, 300_000), 0, 0).unwrap();

    let first_token = reserved_token(registry.reserve_claim(session_id, first, 0, 0).unwrap());
    assert_eq!(
        registry.reserve_claim(session_id, first, 0, 1).unwrap(),
        PairingClaimReservation::Busy
    );
    assert_eq!(
        registry.reserve_claim(session_id, second, 0, 1).unwrap(),
        PairingClaimReservation::Busy
    );
    registry.release_claim(first_token, 0, 1).unwrap();

    for attempt in 1..=MAX_PAIRING_ATTEMPTS {
        let token = reserved_token(
            registry
                .reserve_claim(session_id, second, 0, u64::from(attempt) + 1)
                .unwrap(),
        );
        let outcome = registry
            .record_failed_attempt(token, 0, u64::from(attempt) + 1)
            .unwrap();
        if attempt == MAX_PAIRING_ATTEMPTS {
            assert_eq!(outcome, PairingAttemptOutcome::Closed);
        } else {
            assert_eq!(
                outcome,
                PairingAttemptOutcome::Retryable {
                    remaining_attempts: MAX_PAIRING_ATTEMPTS - attempt,
                }
            );
        }
    }
    assert_eq!(registry.active_count(), 0);
    assert_eq!(registry.record_count(), 1);
    assert_eq!(
        registry.reserve_claim(session_id, second, 0, 20),
        Err(PairingSessionRegistryError::TerminalReplay)
    );
}

#[test]
fn expired_provisional_claim_does_not_consume_session() {
    let mut registry = PairingSessionRegistry::new();
    let session_id = session(30);
    registry.create_local(payload(30, 300_000), 0, 0).unwrap();
    let first_token = reserved_token(
        registry
            .reserve_claim(session_id, endpoint(31), 0, 0)
            .unwrap(),
    );
    let second_token = reserved_token(
        registry
            .reserve_claim(
                session_id,
                endpoint(32),
                0,
                PAIRING_PROVISIONAL_CLAIM_TTL_MS,
            )
            .unwrap(),
    );
    assert_eq!(
        registry.release_claim(first_token, 0, PAIRING_PROVISIONAL_CLAIM_TTL_MS),
        Err(PairingSessionRegistryError::ClaimTokenMismatch)
    );
    registry
        .release_claim(second_token, 0, PAIRING_PROVISIONAL_CLAIM_TTL_MS)
        .unwrap();
    assert_eq!(registry.active_count(), 1);
}

#[test]
fn expired_claim_cannot_release_or_consume_attempt_budget() {
    let mut registry = PairingSessionRegistry::new();
    let session_id = session(40);
    let approver = endpoint(41);
    registry.create_local(payload(40, 300_000), 0, 0).unwrap();
    let expired_token = reserved_token(registry.reserve_claim(session_id, approver, 0, 0).unwrap());

    assert_eq!(
        registry.release_claim(expired_token, 0, PAIRING_PROVISIONAL_CLAIM_TTL_MS,),
        Err(PairingSessionRegistryError::NoProvisionalClaim)
    );
    assert_eq!(
        registry.record_failed_attempt(expired_token, 0, PAIRING_PROVISIONAL_CLAIM_TTL_MS,),
        Err(PairingSessionRegistryError::NoProvisionalClaim)
    );
    let token = reserved_token(
        registry
            .reserve_claim(session_id, approver, 0, PAIRING_PROVISIONAL_CLAIM_TTL_MS)
            .unwrap(),
    );
    assert_eq!(
        registry
            .record_failed_attempt(token, 0, PAIRING_PROVISIONAL_CLAIM_TTL_MS,)
            .unwrap(),
        PairingAttemptOutcome::Retryable {
            remaining_attempts: MAX_PAIRING_ATTEMPTS - 1,
        }
    );
}

#[test]
fn active_and_total_record_limits_fail_closed() {
    let mut active = PairingSessionRegistry::new();
    for marker in 1..=MAX_ACTIVE_PAIRING_SESSIONS {
        active
            .create_local(payload(u8::try_from(marker).unwrap(), 300_000), 0, 0)
            .unwrap();
    }
    assert_eq!(
        active.create_local(payload(20, 300_000), 0, 0),
        Err(PairingSessionRegistryError::ActiveSessionLimit)
    );

    let mut records = PairingSessionRegistry::new();
    for marker in 1..=MAX_PAIRING_SESSION_RECORDS {
        let marker = u8::try_from(marker).unwrap();
        records
            .create_local(payload(marker, 300_000), 0, 0)
            .unwrap();
        records.cancel(session(marker), 0, 0).unwrap();
    }
    assert_eq!(records.record_count(), MAX_PAIRING_SESSION_RECORDS);
    assert_eq!(
        records.create_local(payload(100, 300_000), 0, 0),
        Err(PairingSessionRegistryError::SessionRecordLimit)
    );
}

#[test]
fn cancel_tombstone_expires_and_restart_discards_unfinished_sessions() {
    let mut registry = PairingSessionRegistry::new();
    let session_id = session(80);
    registry.create_local(payload(80, 300_000), 0, 0).unwrap();
    registry.cancel(session_id, 0, 0).unwrap();
    assert_eq!(
        registry.create_local(payload(80, 300_000), 0, 0),
        Err(PairingSessionRegistryError::TerminalReplay)
    );

    assert_eq!(registry.prune(300_000, PAIRING_SESSION_CONTROL_TTL_MS), 0);
    registry
        .create_local(
            payload(80, 600_000),
            300_000,
            PAIRING_SESSION_CONTROL_TTL_MS,
        )
        .unwrap();
    assert_eq!(registry.active_count(), 1);

    let restarted = PairingSessionRegistry::new();
    assert_eq!(restarted.active_count(), 0);
    assert_eq!(restarted.record_count(), 0);
}

fn payload(marker: u8, expires_at_ms: u64) -> PairingQrPayload {
    PairingQrPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        offer: PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: session(marker),
            expires_at_ms,
            initiator_endpoint_id: endpoint(marker.wrapping_add(1)),
            initiator_device_id: DeviceId::from_bytes([marker.wrapping_add(2); 32]),
            proposed_device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([marker.wrapping_add(3); 32]),
            encryption_public_key: X25519PublicKey::from_bytes([marker.wrapping_add(4); 32]),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new(format!(
                    "127.0.0.1:{}",
                    10_000_u16 + u16::from(marker)
                ))
                .unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(vec![
                BoundedString::<RELAY_URL_BYTES>::new("https://relay.example/".to_owned()).unwrap(),
            ])
            .unwrap(),
            initiator_nonce: PairingNonce::from_bytes([marker.wrapping_add(5); 32]),
        },
        session_secret: PairingSessionSecret::from_bytes([marker.wrapping_add(6); 32]),
    }
}

fn session(marker: u8) -> PairingSessionId {
    PairingSessionId::from_bytes([marker; 16])
}

fn endpoint(marker: u8) -> IrohEndpointId {
    IrohEndpointId::from_bytes([marker; 32])
}

fn reserved_token(reservation: PairingClaimReservation) -> PairingClaimToken {
    match reservation {
        PairingClaimReservation::Reserved(token) => token,
        PairingClaimReservation::Busy => panic!("pairing claim unexpectedly busy"),
    }
}
