//! Young own-history work remains durable across stop and resumes with its original grace.
use super::*;

#[tokio::test]
async fn shutdown_keeps_a_young_frozen_copy_and_restart_sends_it_only_after_its_grace() {
    let account = Account::new(2);
    let directory = tempfile::tempdir().unwrap();
    let author = account.install(0, directory.path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    install_own_route(&author, &endpoint, &account.devices[0]);
    tokio::time::pause();
    let stamp = wall_now_ms();
    let clock = CarrierClock::Tokio {
        wall_ms: stamp,
        at: Instant::now(),
    };
    let peer = AccountId::from_bytes([86; 32]);
    let seq = incoming(&author, &account.devices[0], account.id(), peer, 86);
    read(&author, account.id(), peer, seq, stamp);
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        clock,
        mailbox.hook(),
    );
    worker.stop().await;
    assert_eq!(mailbox.count(), 0);
    let rows = own_sends(&author, account.id());
    assert_eq!(rows.len(), 1);
    let key = hub_store::mailbox::send_intent::SendKey::of(&rows[0]);
    let before = author.store().mailbox().load_send(key).unwrap().unwrap();
    assert!(before.inner.is_some());
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        clock,
        mailbox.hook(),
    );
    tokio::time::sleep(GRACE - Duration::from_millis(100)).await;
    assert_eq!(mailbox.count(), 0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    mailbox.wait_for(1).await;
    worker.stop().await;
    assert_eq!(mailbox.count(), 1);
    let after = author.store().mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(before.inner, after.inner);
    endpoint.close().await;
}
