//! Complete recovery authority needs no invented card and creates no activation effects.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox_next::test_support::Fixture;
#[test]
fn complete_data_only_selection_is_bound_without_installing_routes_or_identity() {
    let fixture = Fixture::new();
    let before = fixture.store.persisted_rows_fingerprint().unwrap();
    let history = fixture
        .store
        .prepare_mailbox_account_restore_history(
            &fixture.local.authority,
            fixture.local.endpoint.endpoint_id(),
            [1; 32],
        )
        .unwrap();
    assert!(history.card.is_none());
    assert!(history.friend_snapshot().is_none());
    assert_eq!(history.snapshot().account_id, fixture.local.account());
    assert_eq!(&history.snapshot().manifest, fixture.local.manifest());
    assert_eq!(history.governance(), fixture.local.authority.operations());
    assert_eq!(
        history.snapshot().commitment.operation_count as usize,
        history.governance().len()
    );
    assert_eq!(fixture.store.persisted_rows_fingerprint().unwrap(), before);
}
#[test]
fn local_attempt_binding_cannot_be_omitted() {
    let fixture = Fixture::new();
    assert!(
        fixture
            .store
            .prepare_mailbox_account_restore_history(
                &fixture.local.authority,
                fixture.local.endpoint.endpoint_id(),
                [0; 32],
            )
            .is_err()
    );
    assert!(
        fixture
            .store
            .prepare_mailbox_account_restore_history(
                &fixture.local.authority,
                IrohEndpointId::from_bytes([0; 32]),
                [1; 32],
            )
            .is_err()
    );
}
