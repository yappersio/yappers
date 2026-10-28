//! Explicit signup, durable MRS installation and root-free initial Allocate use the real loopback service.
//! No external discovery, relay, push gateway or configured remote service participates.
use super::*;
use hub_app::mailbox_next::{fetch::FetchCoordinator, initial_setup::signup_on_session};
use hub_core::mailbox_next::{ops::FrameKind, replies::ControlState, requests::AuthRole};
use hub_net::{EndpointMode, mailbox_catalog::MailboxCatalog, protocols::mailbox::MailboxClient};
#[path = "../support/current_mailbox.rs"]
mod current_mailbox;

#[tokio::test]
async fn real_signup_installs_fresh_control_before_allocate_then_root_can_close() {
    let directory = tempfile::tempdir().unwrap();
    let service = current_mailbox::start(directory.path()).await;
    let server = service.service();
    let pin = StorePin::configured(server.store_id(), server.service_key());
    let loaded = MailboxCatalog::from_configuration(vec![(
        pin,
        CanonicalBytes::from_value(&server.catalog_entry().unwrap()).unwrap(),
    )])
    .unwrap();
    assert!(loaded.issues.is_empty());
    let configured = loaded.catalog.get(pin.store_id()).unwrap();
    let account = Account::new_unconfigured(WORDS, 81);
    let root = root(&account);
    let node = account
        .app
        .unlock_local_device_password(&VaultPassword::new("current-first-contact-fixture"), 1000)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let client = MailboxClient::new();
    let session = client
        .connect(node.endpoint(), service.endpoint_addr())
        .await
        .unwrap();
    let coordinator = FetchCoordinator::new(account.id);
    let mut opportunity = coordinator.begin().unwrap();
    let initial = signup_on_session(
        &root,
        configured,
        &session,
        &mut opportunity,
        None,
        hub_core::time::unix_now_ms_saturating(),
        &mut Entropy(91),
    )
    .await
    .unwrap();
    let authority =
        ValidatedMailboxAuthority::validate(account.id, account.operations.clone()).unwrap();
    let image = compose_initial_state(
        &root,
        &account.device,
        &authority,
        &[initial],
        &mut Entropy(101),
    )
    .unwrap();
    let prepared = account
        .app
        .store()
        .mailbox()
        .prepare_control_authority(account.id, authority)
        .unwrap();
    account
        .app
        .store()
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    let prepared = account
        .app
        .store()
        .mailbox()
        .prepare_control_image(account.id, image, |_| Some(pin.service_key()))
        .unwrap();
    account
        .app
        .store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
    root.lock();
    let slot = account
        .app
        .store()
        .mailbox()
        .prepare_slot(
            account.id,
            &account.device,
            pin.store_id(),
            pin.service_key(),
            None,
        )
        .unwrap();
    let request = slot
        .roster_request(
            account.app.store(),
            &account.device,
            session.binding().exporter(),
            [102; 16],
            FrameKind::ALLOCATE,
        )
        .unwrap();
    let reply = opportunity
        .publish_roster(&session, [102; 16], FrameKind::ALLOCATE, &request)
        .await
        .unwrap();
    assert_eq!(reply.state, ControlState::APPLIED);
    let request = slot
        .authenticate(
            account.app.store(),
            &account.device,
            session.binding().exporter(),
            [103; 16],
        )
        .unwrap();
    let reader = opportunity
        .authenticate(&session, [103; 16], &request)
        .await
        .unwrap();
    assert_eq!(reader.role(), AuthRole::SLOT);
    assert_eq!(reader.authentication_reply().control_revision, 1);
    assert!(opportunity.charged_bytes() > 0);
    assert!(opportunity.charged_bytes() <= hub_app::mailbox_next::fetch::MAX_FETCH_BYTES);
    drop(reader);
    drop(session);
    node.shutdown().await;
    service.shutdown().await.unwrap();
}
