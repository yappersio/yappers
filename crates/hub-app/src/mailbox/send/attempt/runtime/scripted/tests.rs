//! Real runtime completion keeps exact frozen bytes across remote refusal and metadata refresh.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::send::attempt::tests::fixture::{facts, frozen};
use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};
use hub_store::mailbox::test_support::{Entropy, Fixture};

#[tokio::test]
async fn a_scoped_retry_reply_cannot_become_storage_or_device_evidence() {
    let (f, key) = frozen();
    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&f.local.endpoint.to_bytes()),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let service = Fixture::stores().into_iter().next().unwrap();
    let before = f.store.mailbox().load_send(key).unwrap().unwrap();
    let store = Arc::new(f.store);
    let client = MailboxClient::new();
    let catalog = MailboxCatalog::from_configuration(Vec::new())
        .unwrap()
        .catalog;
    let opportunity = crate::mailbox::fetch::FetchCoordinator::new(key.account)
        .begin()
        .unwrap();
    let runtime = ContactAttemptRuntime {
        #[cfg(test)]
        scripted: None,
        admission: &opportunity,
        store: Arc::clone(&store),
        device: Arc::new(f.local.device),
        blocking: Arc::new(Semaphore::new(2)),
        client: &client,
        endpoint: &endpoint,
        catalog: &catalog,
        backoff: &crate::mailbox::send::attempt::backoff::SendBackoff::default(),
    };
    let report = runtime
        .run_scripted(
            key,
            SendWork::Put(service),
            facts(3000),
            Instant::now() + std::time::Duration::from_secs(5),
            Arc::new(|| Box::pin(async { false })),
        )
        .await
        .unwrap();
    assert!(report.observation.is_none());
    let after = store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(after.row.progress, DeliveryProgress::SENDING);
    assert_eq!(after.inner, before.inner);
    assert_eq!(after.row.not_after, before.row.not_after);
    let destination = after
        .row
        .destinations
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap();
    assert!(!destination.ever_committed);
    assert!(destination.retry_at_ms >= 33_000);
    endpoint.close().await;
}

#[tokio::test]
async fn metadata_arriving_during_io_does_not_erase_the_exact_frozen_copy_commit() {
    let (f, key) = frozen();
    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&f.local.endpoint.to_bytes()),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let before = f.store.mailbox().load_send(key).unwrap().unwrap();
    let added = DeviceKeyBundle::generate(1, &mut Entropy(242)).unwrap();
    let operation = f
        .peer
        .root
        .authorize_device(
            &added,
            hub_crypto::IrohEndpointSecret::from_bytes([243; 32]).endpoint_id(),
            hub_core::governance::GovernanceRefs::new(f.peer.authority.governance_heads().to_vec())
                .unwrap(),
            1,
        )
        .unwrap();
    let mut operations = f.peer.authority.operations().to_vec();
    operations.push(operation);
    let authority =
        hub_viewbase::ValidatedMailboxAuthority::validate(f.peer.account(), operations).unwrap();
    let account = f.local.account();
    let store = Arc::new(f.store);
    let db = Arc::clone(&store);
    let hook: Hook = Arc::new(move || {
        let db = Arc::clone(&db);
        let authority = authority.clone();
        Box::pin(async move {
            let prepared = db
                .mailbox()
                .prepare_control_authority(account, authority)
                .unwrap();
            db.mailbox().install_control_authority(prepared).unwrap();
            true
        })
    });
    let client = MailboxClient::new();
    let catalog = MailboxCatalog::from_configuration(Vec::new())
        .unwrap()
        .catalog;
    let opportunity = crate::mailbox::fetch::FetchCoordinator::new(key.account)
        .begin()
        .unwrap();
    let runtime = ContactAttemptRuntime {
        #[cfg(test)]
        scripted: None,
        admission: &opportunity,
        store: Arc::clone(&store),
        device: Arc::new(f.local.device),
        blocking: Arc::new(Semaphore::new(2)),
        client: &client,
        endpoint: &endpoint,
        catalog: &catalog,
        backoff: &crate::mailbox::send::attempt::backoff::SendBackoff::default(),
    };
    let report = runtime
        .run_scripted(
            key,
            SendWork::Put(Fixture::stores().into_iter().next().unwrap()),
            facts(3000),
            Instant::now() + std::time::Duration::from_secs(5),
            hook,
        )
        .await
        .unwrap();
    assert_eq!(report.observation, Some(ContactObservation::Committed));
    let after = store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(after.row.progress, DeliveryProgress::SENT);
    assert_eq!(after.inner, before.inner);
    assert_eq!(after.row.target_manifest, before.row.target_manifest);
    assert!(after.row.targets == before.row.targets);
    assert_eq!(after.row.not_after, before.row.not_after);
    assert!(
        after
            .row
            .destinations
            .as_slice()
            .first()
            .unwrap()
            .decode()
            .unwrap()
            .ever_committed
    );
    endpoint.close().await;
}

/// Tester log 2026-12-05: one copy the mailbox never stored was tried every 5 s for two days.
/// Each attempt that stores nothing now pushes the copy's next one further out, the account
/// keeps one backoff entry for it however many attempts fail, and a stored copy forgets them.
#[tokio::test]
async fn a_copy_the_mailbox_keeps_not_storing_backs_off_and_a_stored_one_starts_over() {
    use crate::mailbox::send::attempt::backoff::SendBackoff;
    let (f, key) = frozen();
    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&f.local.endpoint.to_bytes()),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let store = Arc::new(f.store);
    let client = MailboxClient::new();
    let catalog = MailboxCatalog::from_configuration(Vec::new())
        .unwrap()
        .catalog;
    let backoff = SendBackoff::default();
    let opportunity = crate::mailbox::fetch::FetchCoordinator::new(key.account)
        .begin()
        .unwrap();
    let runtime = ContactAttemptRuntime {
        #[cfg(test)]
        scripted: None,
        admission: &opportunity,
        store: Arc::clone(&store),
        device: Arc::new(f.local.device),
        blocking: Arc::new(Semaphore::new(2)),
        client: &client,
        endpoint: &endpoint,
        catalog: &catalog,
        backoff: &backoff,
    };
    let retry_at = || {
        let row = store.mailbox().load_send(key).unwrap().unwrap().row;
        let destination = row
            .destinations
            .as_slice()
            .first()
            .unwrap()
            .decode()
            .unwrap();
        destination.retry_at_ms
    };
    let attempt = |now: u64, stored: bool| {
        let row = store.mailbox().load_send(key).unwrap().unwrap().row;
        let work = *next_work(&row, facts(now))
            .unwrap()
            .iter()
            .find(|work| matches!(work, SendWork::Put(_) | SendWork::Status(_)))
            .unwrap();
        runtime.run_scripted(
            key,
            work,
            facts(now),
            Instant::now() + std::time::Duration::from_secs(5),
            Arc::new(move || Box::pin(async move { stored })),
        )
    };
    let mut now = 3000;
    let mut waits = Vec::new();
    for _ in 0..7 {
        let report = attempt(now, false).await.unwrap();
        assert!(report.observation.is_none());
        let next = retry_at();
        waits.push(next - now);
        now = next;
    }
    assert_eq!(backoff.len(), 1, "one entry per failing copy");
    // The mailbox's own 30 s hint holds the first waits; past it, the copy's doubling.
    assert!(waits.iter().all(|wait| *wait >= 30_000));
    assert!(*waits.last().unwrap() >= 64_000, "{waits:?}");
    let report = attempt(now, true).await.unwrap();
    assert_eq!(report.observation, Some(ContactObservation::Committed));
    assert_eq!(backoff.len(), 0, "a stored copy starts over");
    endpoint.close().await;
}

/// A copy that keeps failing ends its message's optional protection only once the message
/// reached its recipient; an undelivered message's copy runs to its own deadline.
#[test]
fn only_a_delivered_messages_failing_protection_is_given_up() {
    use hub_core::mailbox::storage_types::client_send::SendPhase;
    let (f, key) = frozen();
    let mut row = f.store.mailbox().load_send(key).unwrap().unwrap().row;
    assert!(crate::mailbox::send::give_up_protection(&row).is_none());
    row.hard_complete = true;
    row.progress = DeliveryProgress::DELIVERED;
    row.phase = SendPhase::HARD_COMPLETE;
    row.soft_pending = 1;
    let ended = crate::mailbox::send::give_up_protection(&row).unwrap();
    assert_eq!(ended.phase, SendPhase::PROTECTION_INCOMPLETE);
    assert_eq!(ended.soft_pending, 0);
    assert_eq!(ended.progress, DeliveryProgress::DELIVERED);
    assert!(next_work(&ended, facts(3000)).unwrap().is_empty());
    assert!(crate::mailbox::send::give_up_protection(&ended).is_none());
}
