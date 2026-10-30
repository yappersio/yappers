//! Logical authority identity is independent of the store publication counter.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::acquisition::tests::fixture::publication;
use hub_core::{bounded::BoundedVec, codec::CanonicalBytes};
use hub_store::mailbox::test_support::Fixture;

#[test]
fn snapshot_revision_must_equal_its_signed_manifest_generation() {
    let f = Fixture::new();
    let (source, locator) = publication(&f);
    let latest = open_latest_authority(
        f.local.account(),
        &locator,
        source.id,
        &source.head.decode().unwrap(),
        &source.pages,
        |_| Some(source.pin),
    )
    .unwrap();
    let generation = u64::from(f.local.manifest().id_body.generation);
    for revision in [generation - 1, generation, generation + 1] {
        let mut start = latest.start().clone();
        start.revision = revision;
        let start = f
            .local
            .device
            .sign_mailbox_account_authority_start(start)
            .unwrap();
        let result = validate_snapshot(
            f.local.account(),
            start,
            latest.authority().operations().to_vec(),
        );
        assert_eq!(result.is_ok(), revision == generation);
    }
}

#[test]
fn pinned_identity_checks_every_binding_and_ignores_the_store_counter() {
    let f = Fixture::new();
    let (source, latest_locator) = publication(&f);
    let mut head = source.head.decode().unwrap();
    let latest = open_latest_authority(
        f.local.account(),
        &latest_locator,
        source.id,
        &head,
        &source.pages,
        |_| Some(source.pin),
    )
    .unwrap();
    let mut locator = latest_locator.clone();
    locator.manifest_id = latest
        .authority()
        .manifest()
        .unwrap()
        .manifest_id
        .into_bytes();
    locator.revision = latest.start().revision;
    locator.plaintext_hash = head.plaintext_hash;
    locator.routes = BoundedVec::new(
        locator
            .routes
            .as_slice()
            .iter()
            .map(|exact| {
                let mut route = exact.decode().unwrap();
                route.record_id = head.record_id;
                CanonicalBytes::from_value(&route).unwrap()
            })
            .collect(),
    )
    .unwrap();
    for counter in [1, 100, u64::MAX] {
        head.revision = counter;
        assert!(
            open_latest_authority(
                f.local.account(),
                &latest_locator,
                source.id,
                &head,
                &source.pages,
                |_| Some(source.pin)
            )
            .is_ok()
        );
        for mismatch in 0..5 {
            let mut pinned = locator.clone();
            match mismatch {
                1 => {
                    let mut routes = pinned.routes.as_slice().to_vec();
                    let mut route = routes[0].decode().unwrap();
                    route.record_id = [88; 32];
                    routes[0] = CanonicalBytes::from_value(&route).unwrap();
                    pinned.routes = BoundedVec::new(routes).unwrap();
                }
                2 => pinned.plaintext_hash = [88; 32],
                3 => pinned.revision += 1,
                4 => pinned.manifest_id = [88; 32],
                _ => {}
            }
            let result = open_record(
                f.local.account(),
                &pinned,
                source.id,
                &head,
                |index| Ok(source.pages[index as usize].clone()),
                |_| Some(source.pin),
            );
            assert_eq!(result.is_ok(), mismatch == 0);
        }
    }
}
