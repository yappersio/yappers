//! Own runtime preserves grace, exact bytes and uncertainty when a service is unavailable.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::{resources::AccountResourceRegistry, send::attempt::tests::own::frozen_own};
use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};

#[test]
fn report_uses_the_actual_grace_instead_of_the_earlier_due_index() {
    let (f, key) = frozen_own();
    let intent = f.store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(
        report(&intent.row, false, None, 7999).unwrap().due_at_ms,
        Some(8000)
    );
    assert_eq!(
        report(&intent.row, false, None, 8000).unwrap().due_at_ms,
        Some(8000)
    );
    let canceled = crate::mailbox::send::cancel(&intent.row).unwrap();
    assert!(
        report(&canceled, false, None, 8000)
            .unwrap()
            .due_at_ms
            .is_none()
    );
}

#[tokio::test]
async fn unavailable_configuration_keeps_exact_status_work_and_original_deadline() {
    let (f, key) = frozen_own();
    let before = f.store.mailbox().load_send(key).unwrap().unwrap();
    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&f.local.endpoint.to_bytes()),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let resources = AccountResourceRegistry::default()
        .get(f.local.account())
        .unwrap();
    let store = Arc::new(f.store);
    let runtime = OwnSendRuntime {
        store: Arc::clone(&store),
        device: Arc::new(f.local.device),
        resources: Arc::clone(&resources),
        endpoint: &endpoint,
        catalog: Arc::new(
            MailboxCatalog::from_configuration(Vec::new())
                .unwrap()
                .catalog,
        ),
    };
    let admitted = resources.fetch.begin().unwrap();
    assert!(runtime.opportunity(key, 8000, admitted).await.is_err());
    let after = store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(after.inner, before.inner);
    assert_eq!(after.row.not_after, before.row.not_after);
    assert_eq!(after.row.intent_seed, before.row.intent_seed);
    let service = after
        .row
        .destinations
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap();
    assert!(service.uncertain);
    assert!(!service.ever_committed);
    assert!((38_000..48_000).contains(&service.retry_at_ms));
    let work = next_work(&after.row, facts_for(service.retry_at_ms)).unwrap();
    assert!(work.contains(&SendWork::Status(service.ticket.decode().unwrap().store_id)));
    assert!(resources.fetch.begin().is_ok());
    endpoint.close().await;
}

#[tokio::test]
async fn a_different_endpoint_cannot_start_an_own_send_or_change_retry_metadata() {
    let (f, key) = frozen_own();
    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[241; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    let resources = AccountResourceRegistry::default()
        .get(f.local.account())
        .unwrap();
    let store = Arc::new(f.store);
    let runtime = OwnSendRuntime {
        store: Arc::clone(&store),
        device: Arc::new(f.local.device),
        resources,
        endpoint: &endpoint,
        catalog: Arc::new(
            MailboxCatalog::from_configuration(Vec::new())
                .unwrap()
                .catalog,
        ),
    };
    assert!(matches!(
        runtime
            .opportunity(key, 8000, runtime.resources.fetch.begin().unwrap())
            .await,
        Err(OwnSendError::Repository(MailboxError::StateChanged))
    ));
    assert_eq!(store.persisted_rows_fingerprint().unwrap(), before);
    endpoint.close().await;
}

#[tokio::test]
async fn selection_requires_the_original_coordinator_and_cannot_restart_its_deadline() {
    let (f, key) = frozen_own();
    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&f.local.endpoint.to_bytes()),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let resources = AccountResourceRegistry::default()
        .get(f.local.account())
        .unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    let store = Arc::new(f.store);
    let runtime = OwnSendRuntime {
        store: Arc::clone(&store),
        device: Arc::new(f.local.device),
        resources: Arc::clone(&resources),
        endpoint: &endpoint,
        catalog: Arc::new(MailboxCatalog::default()),
    };
    tokio::time::pause();
    let other = crate::mailbox::fetch::FetchCoordinator::new(key.account);
    assert!(matches!(
        runtime.opportunity(key, 8000, other.begin().unwrap()).await,
        Err(OwnSendError::Fetch(error)) if matches!(*error, FetchError::Identity)
    ));
    let admitted = resources.fetch.begin().unwrap();
    assert!(matches!(resources.fetch.begin(), Err(FetchError::Busy)));
    tokio::time::advance(crate::mailbox::fetch::MAX_FETCH_TIME).await;
    assert!(matches!(runtime.opportunity(key, 8000, admitted).await,
        Err(OwnSendError::Fetch(error)) if matches!(*error, FetchError::Deadline)
    ));
    assert_eq!(store.persisted_rows_fingerprint().unwrap(), before);
    assert!(resources.fetch.begin().is_ok());
    endpoint.close().await;
}

#[tokio::test]
async fn own_worker_installs_verified_epoch_without_changing_frozen_inner() {
    use hub_store::mailbox::test_support::{owner_image, owner_service};
    let (f, key) = frozen_own();
    let before = f.store.mailbox().load_send(key).unwrap().unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(key.account, owner_image(&f, 2, 1, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&f.local.endpoint.to_bytes()),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let resources = AccountResourceRegistry::default().get(key.account).unwrap();
    let store = Arc::new(f.store);
    let runtime = OwnSendRuntime {
        store: Arc::clone(&store),
        device: Arc::new(f.local.device),
        resources: Arc::clone(&resources),
        endpoint: &endpoint,
        catalog: Arc::new(MailboxCatalog::default()),
    };
    assert!(
        runtime
            .opportunity(key, 8000, resources.fetch.begin().unwrap())
            .await
            .is_err()
    );
    let after = store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(before.inner, after.inner);
    assert_eq!(before.row.not_after, after.row.not_after);
    assert_eq!(before.row.intent_seed, after.row.intent_seed);
    for destination in after.row.destinations.as_slice() {
        let destination = destination.decode().unwrap();
        assert_eq!(destination.ticket.decode().unwrap().epoch, 2);
        assert_eq!(destination.prior.len(), 1);
        assert_eq!(
            destination
                .prior
                .as_slice()
                .first()
                .unwrap()
                .decode()
                .unwrap()
                .ticket
                .decode()
                .unwrap()
                .epoch,
            1
        );
    }
    endpoint.close().await;
}
