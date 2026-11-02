//! Unknown heads retain their exact frames and suppress only the same scoped query.
use super::*;
use hub_core::mailbox::frame_decode::PayloadStatus;
use hub_store::mailbox::acquisition::AcquisitionQuery;

#[tokio::test]
async fn unknown_head_is_retained_without_hot_retry_and_alternate_source_still_verifies() {
    let f = Fixture::new();
    let account = f.peer.account();
    let peer = f.local.account();
    let (mut future, locator) = publication_at(&f, 0);
    future.unknown_head = true;
    let (known, _) = publication_at(&f, 1);
    let store = Arc::new(f.store);
    let coordinator = AcquisitionCoordinator::new();
    assert!(matches!(
        coordinator
            .opportunity(
                Arc::clone(&store),
                latest(account, peer, locator.clone(), None),
                std::slice::from_ref(&future),
                1000,
                &mut Entropy(81)
            )
            .await,
        Err(AcquisitionError::Unsupported)
    ));
    let query = AcquisitionQuery {
        account,
        peer,
        store: future.id,
        kind: RecordKind::ACCOUNT_AUTHORITY,
        record_id: None,
        page_index: 0,
        mode: AcquisitionMode::Automatic,
    };
    let evidence = store
        .mailbox()
        .acquisition_evidence_at(query, hub_core::FORMAT_LEVEL)
        .unwrap()
        .unwrap();
    let exact = evidence.frame.as_slice().to_vec();
    assert!(matches!(
        hub_core::mailbox::ops::MailboxFrame::decode_with_payload_status(&exact)
            .unwrap()
            .payload,
        PayloadStatus::Unknown { .. }
    ));
    assert!(matches!(
        coordinator
            .opportunity(
                Arc::clone(&store),
                latest(account, peer, locator.clone(), None),
                std::slice::from_ref(&future),
                2000,
                &mut Entropy(82)
            )
            .await,
        Err(AcquisitionError::Unsupported)
    ));
    assert_eq!(future.calls.lock().unwrap().len(), 1);
    let mut explicit = latest(account, peer, locator.clone(), None);
    explicit.mode = AcquisitionMode::ExplicitRetry([83; 16]);
    assert!(matches!(
        coordinator
            .opportunity(
                Arc::clone(&store),
                explicit,
                std::slice::from_ref(&future),
                3000,
                &mut Entropy(83)
            )
            .await,
        Err(AcquisitionError::Unsupported)
    ));
    assert_eq!(future.calls.lock().unwrap().len(), 2);
    assert_eq!(
        store
            .mailbox()
            .acquisition_evidence_at(query, hub_core::FORMAT_LEVEL)
            .unwrap()
            .unwrap()
            .frame
            .as_slice(),
        exact
    );
    assert!(
        !store
            .mailbox()
            .fetch_evidence_blocked(account, future.id, None)
            .unwrap()
    );
    assert!(
        !store
            .mailbox()
            .acquisition_response_blocked(AcquisitionQuery {
                page_index: 1,
                ..query
            })
            .unwrap()
    );
    let turn = coordinator
        .opportunity(
            Arc::clone(&store),
            latest(account, peer, locator, None),
            &[future, known],
            4000,
            &mut Entropy(84),
        )
        .await
        .unwrap();
    assert!(matches!(turn.state, AcquisitionState::Latest(_)));
}
