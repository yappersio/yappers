//! Request-policy binding survives public-ID disclosure and disabled index removal.
use super::*;
use hub_core::mailbox_next::{
    allocation_binding::{AllocationBindingExtensions, request_entry_id},
    ids::AllocationId,
};

#[test]
fn foreign_request_id_cannot_register_and_existing_policy_remains_current() {
    let f = Fixture::new(1);
    let valid = policy(&f, 9, true);
    install(&f, &valid, 1);
    let mut foreign = policy(&f, 8, true);
    foreign.entry_id = request_entry_id(AllocationId::from_bytes([44; 32]), &[8; 32]).unwrap();
    let mut bootstrap = foreign.bootstrap.decode().unwrap();
    bootstrap.entries = BoundedVec::new(vec![
        CanonicalBytes::from_value(&RequestEntry {
            store_id: f.store.config.store_id,
            entry_id: foreign.entry_id,
            ext: Default::default(),
        })
        .unwrap(),
    ])
    .unwrap();
    foreign.bootstrap = CanonicalBytes::from_value(&bootstrap).unwrap();
    for candidate in [foreign, {
        let mut missing = policy(&f, 8, true);
        missing.ext = AllocationBindingExtensions::default();
        missing
    }] {
        let pages = publication(
            &f,
            RecordKind::REQUEST_POLICY,
            2,
            2,
            Some([1; 32]),
            &[encode_canonical_body(&candidate).unwrap()],
        );
        assert!(matches!(
            f.store.record_put(
                f.clock,
                &f.actors[0],
                &f.context(0, 55),
                pages.first().unwrap()
            ),
            Err(StoreError::Conflict)
        ));
    }
    assert_eq!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::REQUEST_INDEX, &valid.entry_id))
            .unwrap(),
        Some(f.allocation.into_bytes().to_vec())
    );
    install(&f, &policy(&f, 9, false), 2);
    assert!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::REQUEST_INDEX, &valid.entry_id))
            .unwrap()
            .is_none()
    );
    // A disabled public ID still cannot be installed for a different owner.
    let invalid = policy(&f, 9, true);
    assert!(matches!(
        f.store
            .write(f.clock, false, |tx, now| f.store.install_request_policy_tx(
                tx,
                AllocationId::from_bytes([45; 32]),
                &invalid,
                now
            )),
        Err(StoreError::Conflict)
    ));
}
