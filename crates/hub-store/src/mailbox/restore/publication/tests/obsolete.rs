//! A source withdrawn from the root-bound locator releases its unreferenced current cache.
use super::{resolution::candidate, *};
use crate::mailbox::test_support::owner_access_hash;
use hub_core::bounded::BoundedVec;

#[test]
fn withdrawing_a_source_releases_its_current_publication_instead_of_retaining_it_forever() {
    let (f, owner) = setup();
    let account = f.local.account();
    let pages = vec![vec![7; 100]];
    let cached = f
        .store
        .mailbox()
        .persist_authority_candidate(
            candidate(&owner, &pages, 211),
            &f.local.authority,
            u64::from(f.local.manifest().id_body.generation),
            true,
            None,
            [77; 32],
        )
        .unwrap();
    let mut state = owner_publication_image(&f, 1, 2, 2);
    state.publisher_revision += 1;
    let mut locator = state.own_authority.decode().unwrap();
    locator.routes = BoundedVec::new(
        locator
            .routes
            .into_inner()
            .into_iter()
            .filter(|route| {
                route.decode().unwrap().store.decode().unwrap().store_id != owner.store()
            })
            .collect(),
    )
    .unwrap();
    let mut bootstrap = state.root_bootstrap.decode().unwrap();
    bootstrap.entries = BoundedVec::new(
        bootstrap
            .entries
            .into_inner()
            .into_iter()
            .filter(|entry| entry.decode().unwrap().store_id != owner.store())
            .collect(),
    )
    .unwrap();
    bootstrap.authority_access_hash = owner_access_hash(&locator);
    state.own_authority = CanonicalBytes::from_value(&locator).unwrap();
    state.root_bootstrap = CanonicalBytes::from_value(
        &f.local
            .root
            .sign_mailbox_request_bootstrap(bootstrap)
            .unwrap(),
    )
    .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(account, state, |_| Some(owner_service().public_key()))
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    assert!(
        f.store
            .mailbox()
            .owned_store_headers(account)
            .unwrap()
            .stores
            .contains(&owner.store())
    );
    for _ in 0..2 {
        f.store
            .mailbox()
            .release_publications(
                account,
                f.local.device.device_id(),
                1,
                owner.store(),
                RecordKind::ACCOUNT_AUTHORITY,
            )
            .unwrap();
    }
    assert!(
        f.store
            .mailbox()
            .durable_publication(account, cached.job())
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .record_progress(account, cached.job())
            .unwrap()
            .is_none()
    );
}
