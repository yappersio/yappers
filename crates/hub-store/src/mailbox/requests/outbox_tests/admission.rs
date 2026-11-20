//! Outgoing request growth consumes the same account/peer/evidence fence as incoming R.
use super::*;

#[test]
fn fresh_outgoing_growth_admission_commits_the_exact_document_and_intent() {
    let (f, request, recipient) = outgoing();
    let (view, receipt) = super::super::admission::tests::projection(&f);
    let growth = f
        .store
        .relationships()
        .prepare_growth_admission_for_current(&receipt, &view, request.recipient)
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_request_intent(
            request.clone(),
            &recipient,
            1100,
            |_| Some(owner_service().public_key()),
            &mut Entropy(235),
        )
        .unwrap()
        .with_growth_admission(growth);
    let intent = f.store.mailbox().persist_request_intent(prepared).unwrap();
    let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)
        .unwrap();
    assert!(
        f.store
            .relationships()
            .requested_node(request.sender, request.recipient, node)
            .unwrap()
            .unwrap()
            == intent.request
    );
    crate::relationship::audit(&f.store.database()).unwrap();
}

#[test]
fn stale_or_wrong_peer_growth_cannot_publish_a_request_or_intent() {
    for stale in [false, true] {
        let (f, request, recipient) = outgoing();
        let (view, receipt) = super::super::admission::tests::projection(&f);
        let target = if stale {
            request.recipient
        } else {
            AccountId::from_bytes([236; 32])
        };
        let growth = f
            .store
            .relationships()
            .prepare_growth_admission_for_current(&receipt, &view, target)
            .unwrap();
        let prepared = f
            .store
            .mailbox()
            .prepare_request_intent(
                request.clone(),
                &recipient,
                1100,
                |_| Some(owner_service().public_key()),
                &mut Entropy(237),
            )
            .unwrap()
            .with_growth_admission(growth);
        if stale {
            let tx = crate::durable_write(&f.store.database()).unwrap();
            crate::account_evidence::touch_account_in_write(&tx, request.sender).unwrap();
            tx.commit().unwrap();
        }
        let before = f.store.persisted_rows_fingerprint().unwrap();
        assert!(f.store.mailbox().persist_request_intent(prepared).is_err());
        assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
        assert!(
            f.store
                .mailbox()
                .request_intent(request.sender, request.request_id)
                .unwrap()
                .is_none()
        );
    }
}
