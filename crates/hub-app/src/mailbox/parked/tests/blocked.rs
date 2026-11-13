//! A later accepted block interval settles historical opaque proof without new delivery evidence.
use super::*;
use hub_core::{
    codec::decode_canonical_body,
    mailbox::{copy::CopyHeader, inbox::AckDisposition},
};

#[tokio::test]
async fn blocked_replay_reports_settled_preserves_old_held_evidence_and_emits_no_new_signal() {
    let f = Fixture::new();
    let case = park(
        &f,
        85,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
    );
    let account = f.local.account();
    let peer = f.peer.account();
    let header: CopyHeader = decode_canonical_body(&case.header).unwrap();
    hub_store::mailbox::test_support::record_block_interval(
        &f.store,
        account,
        peer,
        500,
        Some(1500),
    )
    .unwrap();
    let before = receipt_bytes(&f.store, account);
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let report = ParkedReplayCoordinator::new(account)
        .opportunity(
            Arc::clone(&app),
            Arc::new(f.local.device),
            vec![],
            900_000,
            &mut crate::mailbox::fetch::tests::admitted(account),
        )
        .await
        .unwrap();
    assert_eq!(report.settled, 1);
    assert_eq!(report.retained, 0);
    assert!(report.issues.is_empty());
    assert!(
        app.store()
            .parked_unknown(hub_store::ParkedUnknownCategory::MailboxContent, peer)
            .unwrap()
            .is_empty()
    );
    assert!(
        app.store()
            .message_archive()
            .message(account, case.delivery)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        app.store()
            .mailbox()
            .held_disposition(account, Fixture::stores()[0], header.copy_id)
            .unwrap(),
        Some(AckDisposition::STORED)
    );
    no_ack(&app, account);
    assert_eq!(receipt_bytes(app.store(), account), before);
}
