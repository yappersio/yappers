use hub_core::{
    ids::{AccountId, DeviceId, DeviceRouteEnvelopeDigest},
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        RelayUrls, derive_device_route_envelope_digest,
    },
    wire::{Ed25519Signature, WireVersion},
};

use super::super::{
    DeviceRouteInstallOutcome, DeviceRouteSelector, DeviceRouteState, DeviceRouteStoreError,
    decode_record, encode_record, transition,
};

const ACCOUNT: AccountId = AccountId::from_bytes([1; 32]);
const DEVICE: DeviceId = DeviceId::from_bytes([2; 32]);
const SELECTOR: DeviceRouteSelector = DeviceRouteSelector {
    account_id: ACCOUNT,
    device_id: DEVICE,
    device_generation: 1,
};

fn route(
    generation: u64,
    issued_at_ms: u64,
    expires_at_ms: u64,
    marker: u8,
) -> DeviceRouteEnvelope {
    DeviceRouteEnvelope {
        version: WireVersion::new(),
        unsigned: DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id: ACCOUNT,
            device_id: DEVICE,
            device_generation: 1,
            route_generation: generation,
            issued_at_ms,
            expires_at_ms,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        },
        device_signature: Ed25519Signature::from_bytes([marker; 64]),
    }
}

fn digest(marker: u8) -> DeviceRouteEnvelopeDigest {
    DeviceRouteEnvelopeDigest::from_bytes([marker; 32])
}

#[test]
fn first_fresh_route_fixes_local_expiry() {
    let candidate = route(1, 300_000, 900_000, 1);
    let (state, outcome) = transition(None, &candidate, digest(1), 1_000).unwrap();

    assert_eq!(outcome, DeviceRouteInstallOutcome::Inserted);
    assert_eq!(state.maximum_generation(), 1);
    assert_eq!(state.selection_expires_at_ms(), Some(601_000));
    assert_eq!(state.generation_observed_time_high_water_ms(), 1_000);
    assert!(!state.expired());
    assert_eq!(state.selected_envelope(), Some(&candidate));
}

#[test]
fn first_expired_route_creates_tombstone() {
    let candidate = route(1, 1, 100, 1);
    let (state, outcome) = transition(None, &candidate, digest(1), 100).unwrap();

    assert_eq!(outcome, DeviceRouteInstallOutcome::Expired);
    assert_eq!(state.selected_digest(), Some(digest(1)));
    assert_eq!(state.selected_envelope(), None);
    assert_eq!(state.selection_expires_at_ms(), None);
    assert!(state.expired());
}

#[test]
fn exact_replay_advances_high_water_without_renewing_expiry() {
    let candidate = route(1, 1, 600_001, 1);
    let (initial, _) = transition(None, &candidate, digest(1), 100).unwrap();
    let original_expiry = initial.selection_expires_at_ms();
    let (replayed, outcome) = transition(Some(&initial), &candidate, digest(1), 200).unwrap();

    assert_eq!(outcome, DeviceRouteInstallOutcome::AlreadyCurrent);
    assert_eq!(replayed.selection_expires_at_ms(), original_expiry);
    assert_eq!(replayed.generation_observed_time_high_water_ms(), 200);
}

#[test]
fn exact_replay_persists_terminal_expiry() {
    let candidate = route(1, 1, 600_001, 1);
    let (initial, _) = transition(None, &candidate, digest(1), 100).unwrap();
    let (expired, outcome) = transition(Some(&initial), &candidate, digest(1), 600_001).unwrap();

    assert_eq!(outcome, DeviceRouteInstallOutcome::Expired);
    assert!(expired.expired());
    assert_eq!(expired.selected_digest(), Some(digest(1)));
    assert_eq!(expired.selected_envelope(), None);

    let (rollback, outcome) = transition(Some(&expired), &candidate, digest(1), 200).unwrap();
    assert_eq!(outcome, DeviceRouteInstallOutcome::AlreadyCurrent);
    assert!(rollback.expired());
    assert_eq!(rollback.selected_envelope(), None);
}

#[test]
fn equal_different_route_stores_two_sorted_digests() {
    let first = route(1, 1, 10_000, 1);
    let second = route(1, 2, 10_000, 2);
    let (initial, _) = transition(None, &first, digest(9), 100).unwrap();
    let (conflict, outcome) = transition(Some(&initial), &second, digest(3), 200).unwrap();

    assert_eq!(outcome, DeviceRouteInstallOutcome::Conflicted);
    assert_eq!(conflict.conflict_digests(), &[digest(3), digest(9)]);
    assert_eq!(conflict.selected_digest(), None);
    assert_eq!(conflict.selected_envelope(), None);
    assert!(!conflict.expired());
}

#[test]
fn known_conflict_replay_only_advances_high_water() {
    let first = route(1, 1, 10_000, 1);
    let second = route(1, 2, 10_000, 2);
    let (initial, _) = transition(None, &first, digest(1), 100).unwrap();
    let (conflict, _) = transition(Some(&initial), &second, digest(2), 200).unwrap();
    assert!(!conflict.expired());

    let (replay, outcome) = transition(Some(&conflict), &second, digest(2), 10_000).unwrap();

    assert_eq!(outcome, DeviceRouteInstallOutcome::Conflicted);
    assert_eq!(replay.conflict_digests(), conflict.conflict_digests());
    assert_eq!(replay.generation_observed_time_high_water_ms(), 10_000);
    assert!(replay.expired());
    assert_eq!(replay.selected_digest(), None);
    assert_eq!(replay.selected_envelope(), None);
}

#[test]
fn third_digest_rejects_without_changing_prior_state() {
    let first = route(1, 1, 10_000, 1);
    let second = route(1, 2, 10_000, 2);
    let third = route(1, 3, 10_000, 3);
    let (initial, _) = transition(None, &first, digest(1), 100).unwrap();
    let (conflict, _) = transition(Some(&initial), &second, digest(2), 200).unwrap();
    let before = conflict.clone();

    assert!(matches!(
        transition(Some(&conflict), &third, digest(3), 900),
        Err(DeviceRouteStoreError::RouteGenerationConflicted { generation: 1 })
    ));
    assert_eq!(conflict, before);
}

#[test]
fn higher_generation_resets_old_time_high_water() {
    let first = route(1, 1, 1_000, 1);
    let higher = route(2, 100, 10_000, 2);
    let (initial, _) = transition(None, &first, digest(1), 900).unwrap();
    let (updated, outcome) = transition(Some(&initial), &higher, digest(2), 200).unwrap();

    assert_eq!(outcome, DeviceRouteInstallOutcome::Updated);
    assert_eq!(updated.maximum_generation(), 2);
    assert_eq!(updated.generation_observed_time_high_water_ms(), 200);
    assert!(!updated.expired());
}

#[test]
fn higher_expired_generation_replaces_with_tombstone() {
    let first = route(1, 1, 10_000, 1);
    let higher = route(2, 1, 100, 2);
    let (initial, _) = transition(None, &first, digest(1), 10).unwrap();
    let (updated, outcome) = transition(Some(&initial), &higher, digest(2), 100).unwrap();

    assert_eq!(outcome, DeviceRouteInstallOutcome::Expired);
    assert_eq!(updated.maximum_generation(), 2);
    assert_eq!(updated.selected_digest(), Some(digest(2)));
    assert!(updated.expired());
}

#[test]
fn lower_generation_rejects_without_mutation() {
    let higher = route(2, 1, 10_000, 2);
    let lower = route(1, 1, 10_000, 1);
    let (initial, _) = transition(None, &higher, digest(2), 10).unwrap();
    let before = initial.clone();

    assert!(matches!(
        transition(Some(&initial), &lower, digest(1), 500),
        Err(DeviceRouteStoreError::RouteGenerationRollback {
            installed: 2,
            proposed: 1
        })
    ));
    assert_eq!(initial, before);
}

#[test]
fn persisted_route_state_round_trips_all_shapes() {
    let fresh_route = route(1, 1, 10_000, 1);
    let fresh_digest = derive_device_route_envelope_digest(&fresh_route).unwrap();
    let (fresh, _) = transition(None, &fresh_route, fresh_digest, 10).unwrap();
    let encoded = encode_record(&fresh, SELECTOR).unwrap();
    assert_eq!(decode_record(&encoded, SELECTOR).unwrap(), fresh);

    let (expired, _) = transition(Some(&fresh), &fresh_route, fresh_digest, 10_000).unwrap();
    let encoded = encode_record(&expired, SELECTOR).unwrap();
    assert_eq!(decode_record(&encoded, SELECTOR).unwrap(), expired);

    let other = route(1, 2, 20_000, 2);
    let other_digest = derive_device_route_envelope_digest(&other).unwrap();
    let (conflict, _) = transition(Some(&fresh), &other, other_digest, 20).unwrap();
    let encoded = encode_record(&conflict, SELECTOR).unwrap();
    assert_eq!(decode_record(&encoded, SELECTOR).unwrap(), conflict);
}

#[test]
fn invalid_conflict_cardinality_is_not_encodable() {
    let invalid = DeviceRouteState {
        maximum_generation: 1,
        selected_digest: None,
        selected_envelope: None,
        selection_expires_at_ms: None,
        conflict_digests: vec![digest(1)],
        generation_observed_time_high_water_ms: 10,
        expired: false,
    };
    assert!(encode_record(&invalid, SELECTOR).is_err());
}

#[test]
fn zero_account_or_device_selector_is_invalid() {
    assert!(
        DeviceRouteSelector {
            account_id: AccountId::from_bytes([0; 32]),
            ..SELECTOR
        }
        .validate()
        .is_err()
    );
    assert!(
        DeviceRouteSelector {
            device_id: DeviceId::from_bytes([0; 32]),
            ..SELECTOR
        }
        .validate()
        .is_err()
    );
}

#[test]
fn zero_observed_high_water_is_not_encodable() {
    let candidate = route(1, 1, 10_000, 1);
    let (mut state, _) = transition(None, &candidate, digest(1), 10).unwrap();
    state.generation_observed_time_high_water_ms = 0;

    assert!(encode_record(&state, SELECTOR).is_err());
}

#[test]
fn zero_present_digest_is_not_encodable() {
    let candidate = route(1, 1, 100, 1);
    let (mut tombstone, _) = transition(None, &candidate, digest(1), 100).unwrap();
    tombstone.selected_digest = Some(digest(0));
    assert!(encode_record(&tombstone, SELECTOR).is_err());

    let first = route(1, 1, 10_000, 1);
    let second = route(1, 2, 10_000, 2);
    let (selected, _) = transition(None, &first, digest(1), 10).unwrap();
    let (mut conflict, _) = transition(Some(&selected), &second, digest(2), 20).unwrap();
    conflict.conflict_digests[0] = digest(0);
    assert!(encode_record(&conflict, SELECTOR).is_err());
}
