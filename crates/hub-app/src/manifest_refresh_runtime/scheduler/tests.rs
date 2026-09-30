use hub_core::ids::{AccountId, DeviceId};
use iroh::{EndpointAddr, SecretKey};

use super::{RefreshCompletion, finish_completion, initial_route_map, select_routes};
use crate::{
    MAX_MANIFEST_REFRESH_RETRY_ROUTES, ManifestRefreshRetryReport, ManifestRefreshRetryRoute,
    ManifestRefreshRetryRuntimeError, ManifestRefreshRetryTrigger,
};

fn route(index: u16) -> ManifestRefreshRetryRoute {
    let mut key = [0_u8; 32];
    key[..2].copy_from_slice(&index.to_be_bytes());
    ManifestRefreshRetryRoute::new(
        AccountId::from_bytes([1; 32]),
        DeviceId::from_bytes(key),
        1,
        EndpointAddr::new(SecretKey::from_bytes(&key).public()),
    )
}

#[test]
fn route_bounds_duplicates_and_round_robin_are_deterministic() {
    assert!(matches!(
        initial_route_map(vec![route(1), route(1)]),
        Err(ManifestRefreshRetryRuntimeError::DuplicateInitialRoute)
    ));
    assert!(matches!(
        initial_route_map(
            (0..=MAX_MANIFEST_REFRESH_RETRY_ROUTES)
                .map(|index| route(u16::try_from(index + 1).unwrap()))
                .collect()
        ),
        Err(ManifestRefreshRetryRuntimeError::RouteCapacityExceeded)
    ));

    let routes = initial_route_map((1..=6).map(route).collect()).unwrap();
    let mut cursor = 0;
    let first = select_routes(&routes, &mut cursor);
    let second = select_routes(&routes, &mut cursor);
    assert_eq!(first.len(), 4);
    assert_eq!(second.len(), 4);
    assert_eq!(first[0], second[2]);
    assert_eq!(first[1], second[3]);
}

#[test]
fn success_retires_every_pending_route_for_the_refreshed_account() {
    let mut routes = initial_route_map(vec![route(1), route(2)]).unwrap();
    let other = ManifestRefreshRetryRoute::new(
        AccountId::from_bytes([9; 32]),
        DeviceId::from_bytes([3; 32]),
        1,
        EndpointAddr::new(SecretKey::from_bytes(&[3; 32]).public()),
    );
    routes.insert(other.key(), other.clone());
    let account = AccountId::from_bytes([1; 32]);
    let mut revisions = [(account, 1_u64), (other.account_id, 1_u64)]
        .into_iter()
        .collect();
    let (snapshots, _) = tokio::sync::watch::channel(None);

    finish_completion(
        &mut routes,
        &mut revisions,
        &snapshots,
        RefreshCompletion {
            trigger: ManifestRefreshRetryTrigger::Interval,
            report: ManifestRefreshRetryReport {
                succeeded: 1,
                ..ManifestRefreshRetryReport::default()
            },
            successful_account: Some((account, 1)),
            reply: None,
        },
    );

    assert_eq!(routes.len(), 1);
    assert_eq!(routes.get(&other.key()), Some(&other));
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions.get(&other.account_id), Some(&1));
}

#[test]
fn in_flight_success_cannot_retire_a_newer_upsert() {
    let mut routes = initial_route_map(vec![route(1)]).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let mut revisions = [(account, 2_u64)].into_iter().collect();
    let (snapshots, _) = tokio::sync::watch::channel(None);

    finish_completion(
        &mut routes,
        &mut revisions,
        &snapshots,
        RefreshCompletion {
            trigger: ManifestRefreshRetryTrigger::Interval,
            report: ManifestRefreshRetryReport {
                succeeded: 1,
                ..ManifestRefreshRetryReport::default()
            },
            successful_account: Some((account, 1)),
            reply: None,
        },
    );

    assert_eq!(routes.len(), 1);
    assert_eq!(revisions.get(&account), Some(&2));
}
