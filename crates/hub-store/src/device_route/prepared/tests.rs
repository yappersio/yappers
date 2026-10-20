use hub_core::{
    device_route_state::DeviceRouteStateParts,
    ids::{AccountId, DeviceId, DeviceRouteEnvelopeDigest},
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        RelayUrls, derive_device_route_envelope_digest,
    },
    wire::{Ed25519Signature, WireVersion},
};

use super::super::{
    DeviceRouteSelector, DeviceRouteState, decode_record, encode_record, transition,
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
            ext: Default::default(),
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
fn persisted_route_state_encoding_is_byte_stable() {
    let candidate = route(7, 111, 600_111, 0x5a);
    let candidate_digest = derive_device_route_envelope_digest(&candidate).unwrap();
    let (state, _) = transition(None, &candidate, candidate_digest, 222).unwrap();
    let encoded = encode_record(&state, SELECTOR).unwrap();

    assert_eq!(
        blake3::hash(&encoded).to_hex().as_str(),
        "9f6bfc2bc11b6f2dae01377eaf567842e05d3788d5c9248a8b30383f49e0dd98"
    );
}

#[test]
fn invalid_conflict_cardinality_is_not_encodable() {
    let invalid = DeviceRouteStateParts {
        maximum_generation: 1,
        selected_digest: None,
        selected_envelope: None,
        selection_expires_at_ms: None,
        conflict_digests: vec![digest(1)],
        generation_observed_time_high_water_ms: 10,
        expired: false,
    };
    assert!(DeviceRouteState::from_parts(invalid).is_err());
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
    let candidate_digest = derive_device_route_envelope_digest(&candidate).unwrap();
    let (state, _) = transition(None, &candidate, candidate_digest, 10).unwrap();
    let mut state = state.into_parts();
    state.generation_observed_time_high_water_ms = 0;

    assert!(DeviceRouteState::from_parts(state).is_err());
}

#[test]
fn zero_present_digest_is_not_encodable() {
    let candidate = route(1, 1, 100, 1);
    let candidate_digest = derive_device_route_envelope_digest(&candidate).unwrap();
    let (tombstone, _) = transition(None, &candidate, candidate_digest, 100).unwrap();
    let mut tombstone = tombstone.into_parts();
    tombstone.selected_digest = Some(digest(0));
    assert!(DeviceRouteState::from_parts(tombstone).is_err());

    let first = route(1, 1, 10_000, 1);
    let second = route(1, 2, 10_000, 2);
    let first_digest = derive_device_route_envelope_digest(&first).unwrap();
    let second_digest = derive_device_route_envelope_digest(&second).unwrap();
    let (selected, _) = transition(None, &first, first_digest, 10).unwrap();
    let (conflict, _) = transition(Some(&selected), &second, second_digest, 20).unwrap();
    let mut conflict = conflict.into_parts();
    conflict.conflict_digests[0] = digest(0);
    assert!(DeviceRouteState::from_parts(conflict).is_err());
}
