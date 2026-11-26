use super::*;
use hub_core::ids::{DeviceId, PacketId};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection, OsEntropy};
use hub_store::CopiedArchiveMessage;

#[tokio::test]
async fn startup_finishes_a_local_clear_interrupted_between_batches() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let account = AccountId::from_bytes([10; 32]);
    let peer = AccountId::from_bytes([11; 32]);
    for index in 1..=129u64 {
        let mut id = [0; 16];
        id[..8].copy_from_slice(&index.to_be_bytes());
        let mut packet = [0; 32];
        packet[..8].copy_from_slice(&index.to_be_bytes());
        store
            .message_archive()
            .admit_copied(
                &device,
                account,
                CopiedArchiveMessage {
                    sibling_device_id: DeviceId::from_bytes([12; 32]),
                    sibling_device_generation: 1,
                    peer_account_id: peer,
                    direction: LocalMessageDirection::Outgoing,
                    delivery_id: hub_store::dm_id_fixtures::bound_id_with_salt(account, id),
                    packet_id: PacketId::from_bytes(packet),
                    created_at_ms: 1000 + index,
                    content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    body: &hub_store::dm_id_fixtures::salted(
                        hub_store::dm_id_fixtures::bound_id_with_salt(account, id),
                        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                        &hub_core::direct_message::DirectMessage::encode_text(
                            "restart",
                            None,
                            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                        )
                        .unwrap(),
                    ),
                },
                2000,
                &mut OsEntropy,
            )
            .unwrap();
    }
    assert_eq!(
        store
            .message_archive()
            .clear_conversation_with_outcome_at(account, peer, 3000)
            .unwrap()
            .0,
        129
    );
    assert_eq!(
        store
            .message_archive()
            .usage(account, peer)
            .unwrap()
            .total_messages,
        65
    );
    drop(store);
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let worker = AccountPendingCleanupRuntime::spawn(&app, account);
    let mut progress = worker.progress.clone();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while progress.borrow_and_update().0 {
            progress.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(
        app.store()
            .message_archive()
            .usage(account, peer)
            .unwrap()
            .total_messages,
        0
    );
    assert_eq!(
        app.store()
            .message_archive()
            .reclaim_cleared_batch(account)
            .unwrap(),
        (0, false)
    );
    worker.shutdown().await;
}
