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
