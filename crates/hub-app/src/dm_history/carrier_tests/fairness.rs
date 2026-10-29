//! Unavailable source rows cannot pin the account worker to its first bounded page.
use super::*;
use crate::dm_history::carrier::turn::{Scan, select};

#[tokio::test]
async fn deferred_first_page_does_not_hide_a_later_source_after_control_catches_up() {
    let account = Account::new(2);
    let directory = tempfile::tempdir().unwrap();
    let app = account.install(0, directory.path());
    let device = &account.devices[0];
    let now = wall_now_ms();
    for marker in 1..=17 {
        let peer = AccountId::from_bytes([marker; 32]);
        let seq = incoming(&app, device, account.id(), peer, marker);
        read(&app, account.id(), peer, seq, now);
    }
    let original = intents(&app, account.id());
    assert_eq!(original.len(), 17);
    let identity = app.store().local_identity().unwrap().unwrap();
    let first = select(&app, device, identity, Scan::default(), now).unwrap();
    assert!(first.key.is_none());
    assert_eq!(first.scan.source_after, original[15].history_seq);
    assert_eq!(intents(&app, account.id()).len(), 17);
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    install_own_route(&app, &endpoint, device);
    let second = select(&app, device, identity, first.scan, now + 6_000).unwrap();
    let selected = app
        .store()
        .mailbox()
        .load_send(second.key.unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(selected.row.semantic_id, original[16].delivery_id);
    assert_eq!(selected.row.source_revision, original[16].history_seq);
    assert_eq!(intents(&app, account.id()).len(), 16);
    let completed = select(&app, device, identity, second.scan, now + 6_000).unwrap();
    assert!(completed.key.is_none());
    assert_eq!(
        completed.wake_at_ms,
        Some(now + 30_000),
        "deferred earlier rows retain their retry across the full sweep"
    );
    endpoint.close().await;
}
