//! Explicit signup, durable MRS installation and root-free initial Allocate use the real loopback service.
//! No external discovery, relay, push gateway or configured remote service participates.
use super::*;
use hub_app::mailbox::{
    fetch::FetchCoordinator,
    initial_setup::{SignupTurn, signup_on_session},
};
use hub_core::mailbox::{ops::FrameKind, replies::ControlState, requests::AuthRole};
use hub_net::{EndpointMode, protocols::mailbox::MailboxClient};
#[path = "../support/current_mailbox.rs"]
mod current_mailbox;

#[tokio::test]
async fn real_signup_installs_fresh_control_before_allocate_then_root_can_close() {
    let directory = tempfile::tempdir().unwrap();
    let service = current_mailbox::start(directory.path()).await;
    let server = service.service();
    let pin = StorePin::configured(server.store_id(), server.service_key());
    let catalog = current_mailbox::catalog(&service);
    let configured = catalog.get(pin.store_id()).unwrap();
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
    assert_eq!(
        hub_net::endpoint_purpose(service.endpoint_addr().id),
        Some(hub_net::ConnectionPurpose::mailbox()),
        "the mailbox client tags its authenticated store"
    );
    let coordinator = FetchCoordinator::new(account.id);
    let mut opportunity = coordinator.begin().unwrap();
    let mut turn = SignupTurn::new(opportunity.deadline());
    let initial = signup_on_session(
        &account.app,
        &root,
        configured,
        &session,
        &mut opportunity,
        &mut turn,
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
        &[],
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
    assert!(opportunity.charged_bytes() <= hub_app::mailbox::fetch::MAX_FETCH_BYTES);
    drop(reader);
    drop(session);
    node.shutdown().await;
    service.shutdown().await.unwrap();
}

/// Real-network round 4 (2026-11-22): a store asks work of every signup once a quarter of its
/// daily signups are spent (MS-4), and a client that never solved it was locked out of that
/// store until the day ended. With the day's signups past a quarter, a fresh account still
/// signs up: it fetches the store's offer, solves its bits and signs up with the proof.
#[tokio::test]
async fn a_signup_solves_the_work_a_store_asks_once_its_day_runs_low() {
    use hub_core::{
        codec::{decode_canonical_body, encode_canonical_body},
        mailbox::storage_types::control_rows::ControlCounter,
    };
    use redb::{ReadableDatabase, TableDefinition};
    const COUNTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("mailbox.signup_counts");
    // The store-wide signups of this hour: tag 0xa1, then the hour bucket (big endian).
    let hour = hub_core::time::unix_now_ms_saturating() / 3_600_000;
    let mut hour_key = vec![0xa1_u8];
    hour_key.extend_from_slice(&hour.to_be_bytes());
    let hour_count = |path: &std::path::Path| -> u32 {
        let db = redb::Database::open(path).unwrap();
        let read = db.begin_read().unwrap();
        let table = read.open_table(COUNTS).unwrap();
        table.get(hour_key.as_slice()).unwrap().map_or(0, |row| {
            decode_canonical_body::<ControlCounter>(row.value())
                .unwrap()
                .count
        })
    };
    let directory = tempfile::tempdir().unwrap();
    let ledger = directory.path().join(hub_mailbox::hosting::LEDGER_FILE);
    current_mailbox::start(directory.path())
        .await
        .shutdown()
        .await
        .unwrap();
    {
        // 70 signups this hour, past a quarter of the hourly reference of 256: the store's
        // floor is 4 bits.
        let db = redb::Database::open(&ledger).unwrap();
        let write = db.begin_write().unwrap();
        {
            let mut table = write.open_table(COUNTS).unwrap();
            let row = ControlCounter {
                bucket: hour,
                count: 70,
                ext: Default::default(),
            };
            table
                .insert(
                    hour_key.as_slice(),
                    encode_canonical_body(&row).unwrap().as_slice(),
                )
                .unwrap();
        }
        write.commit().unwrap();
    }
    let service = current_mailbox::start(directory.path()).await;
    let server = service.service();
    let pin = StorePin::configured(server.store_id(), server.service_key());
    let catalog = current_mailbox::catalog(&service);
    let configured = catalog.get(pin.store_id()).unwrap();
    let account = Account::new_unconfigured(WORDS, 82);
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
    let mut turn = SignupTurn::new(opportunity.deadline());
    signup_on_session(
        &account.app,
        &root,
        configured,
        &session,
        &mut opportunity,
        &mut turn,
        hub_core::time::unix_now_ms_saturating(),
        &mut Entropy(92),
    )
    .await
    .expect("a signup under hourly load solves the store's work");
    root.lock();
    drop(session);
    node.shutdown().await;
    service.shutdown().await.unwrap();
    assert_eq!(hour_count(&ledger), 71, "the signup with work committed");
}
