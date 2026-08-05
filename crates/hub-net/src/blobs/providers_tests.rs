use hub_core::ids::{AccountId, DeviceId};

use super::*;

#[test]
fn ordering_prefers_fewer_failures_then_recent_success_then_key() {
    let older_success = key(3);
    let recent_success = key(2);
    let never_tried = key(1);
    let recovered_failure = key(4);
    let mut health = ProviderHealth::new();
    health.record_success(older_success, 100);
    health.record_success(recent_success, 200);
    health.record_failure(recovered_failure, 0);

    let ordered = health
        .ordered_candidates(
            &[
                candidate(recovered_failure),
                candidate(older_success),
                candidate(never_tried),
                candidate(recent_success),
            ],
            1_000,
        )
        .unwrap();

    assert_eq!(
        ordered.into_iter().map(|item| item.key).collect::<Vec<_>>(),
        [
            recent_success,
            older_success,
            never_tried,
            recovered_failure
        ]
    );
}

#[test]
fn failures_apply_exponential_backoff_with_a_cap() {
    let provider = key(1);
    let candidate = candidate(provider);
    let mut health = ProviderHealth::new();

    health.record_failure(provider, 100);
    assert!(
        health
            .ordered_candidates(&[candidate], 1_099)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        health.ordered_candidates(&[candidate], 1_100).unwrap(),
        [candidate]
    );

    for failure in 1..20 {
        health.record_failure(provider, 1_100 + failure);
    }
    let snapshot = health.snapshot(provider).unwrap();
    let last_failure_ms = 1_119;
    assert_eq!(
        snapshot.eligible_at_ms,
        last_failure_ms + MAX_PROVIDER_BACKOFF_MS
    );
    assert!(
        health
            .ordered_candidates(&[candidate], snapshot.eligible_at_ms - 1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        health
            .ordered_candidates(&[candidate], snapshot.eligible_at_ms)
            .unwrap(),
        [candidate]
    );
}

#[test]
fn failed_candidate_is_excluded_while_an_alternate_remains() {
    let failed = key(1);
    let alternate = key(2);
    let mut health = ProviderHealth::new();
    health.record_failure(failed, 100);

    assert_eq!(
        health
            .ordered_candidates(&[candidate(failed), candidate(alternate)], 100)
            .unwrap(),
        [candidate(alternate)]
    );
}

#[test]
fn success_clears_failures_and_backoff_immediately() {
    let provider = key(1);
    let candidate = candidate(provider);
    let mut health = ProviderHealth::new();
    health.record_failure(provider, 1_000);
    health.record_failure(provider, 1_001);

    health.record_success(provider, 1_002);

    assert_eq!(
        health.snapshot(provider),
        Some(ProviderHealthSnapshot {
            consecutive_failures: 0,
            last_success_ms: Some(1_002),
            eligible_at_ms: 1_002,
        })
    );
    assert_eq!(
        health.ordered_candidates(&[candidate], 1_002).unwrap(),
        [candidate]
    );
}

#[test]
fn more_than_eight_candidates_are_rejected() {
    let candidates: Vec<_> = (1..=9).map(|value| candidate(key(value))).collect();

    assert_eq!(
        ProviderHealth::new().ordered_candidates(&candidates, 0),
        Err(ProviderSelectionError::TooManyCandidates {
            count: 9,
            max: MAX_PROVIDER_CANDIDATES,
        })
    );
}

fn key(value: u8) -> ProviderCandidateKey {
    ProviderCandidateKey {
        account_id: AccountId::from_bytes([value; 32]),
        device_id: DeviceId::from_bytes([value; 32]),
        device_generation: u32::from(value),
    }
}

fn candidate(key: ProviderCandidateKey) -> ProviderCandidate<u8> {
    ProviderCandidate::new(key, key.device_generation as u8)
}
