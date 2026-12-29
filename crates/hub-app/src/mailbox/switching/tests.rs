//! Real local Describe, signup, grant PUT/Get, confirmation and reverse-selection checks.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
use super::*;
use crate::service_test_support::{CurrentService, fresh_account};
use hub_core::ids::AccountId;
use hub_mailbox::hosting::{HostIdentity, HostedService, ServeOptions};

#[tokio::test]
async fn private_home_check_blocks_unlisted_accounts_and_typed_consent_precedes_any_change() {
    let defaults = CurrentService::pair().await;
    let (_dir, app, node, root) = fresh_account().await;
    defaults.bootstrap(&app, &node, &root).await;
    let account = root.root().account_id();
    let original = app.mailbox_providers().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let store = StoreId::from_bytes([73; 16]);
    let identity = Arc::new(HostIdentity::open(home_dir.path(), store).unwrap());
    let home = HostedService::start(
        identity,
        ServeOptions {
            mode: hub_net::EndpointMode::LocalOnly,
            allowed_accounts: std::collections::BTreeSet::from([account]),
            cache_bytes: 8 * 1024 * 1024,
            ..ServeOptions::default()
        },
    )
    .await
    .unwrap();
    let lookup = iroh::address_lookup::memory::MemoryLookup::new();
    lookup.add_endpoint_info(home.endpoint_addr());
    node.endpoint().address_lookup().unwrap().add(lookup);
    let mut entries = app.mailbox_catalog().unwrap().source_entries().to_vec();
    entries.push((
        hub_net::mailbox_probe::StorePin::configured(store, home.service().service_key()),
        CanonicalBytes::from_value(&home.service().catalog_entry().unwrap()).unwrap(),
    ));
    let catalog = Arc::new(MailboxCatalog::from_configuration(entries).unwrap().catalog);
    let (_bob_dir, bob, bob_node, bob_root) = fresh_account().await;
    defaults.bootstrap(&bob, &bob_node, &bob_root).await;
    let bob_lookup = iroh::address_lookup::memory::MemoryLookup::new();
    bob_lookup.add_endpoint_info(home.endpoint_addr());
    bob_node
        .endpoint()
        .address_lookup()
        .unwrap()
        .add(bob_lookup);
    let refused = check_mailbox(
        &bob,
        &bob_root,
        bob_node.endpoint(),
        bob_node.signing_device(),
        Arc::clone(&catalog),
        &[store],
        store,
        hub_core::time::unix_now_ms_saturating(),
    )
    .await;
    assert_eq!(refused.passed, 3);
    assert_eq!(refused.reason, Some("account_not_allowed"));
    assert_eq!(home.service().statistics().unwrap().store.allocations, 0);
    assert!(
        bob.store()
            .mailbox()
            .next_mailbox_update(bob_root.root().account_id())
            .unwrap()
            .is_none()
    );
    bob_node.shutdown().await;
    let now = hub_core::time::unix_now_ms_saturating();
    assert!(
        prepare_confirmed_change(
            &app,
            &root,
            node.signing_device(),
            &catalog,
            &[store],
            CONFIRM_EN,
            "en",
            now
        )
        .is_err()
    );
    assert!(
        app.store()
            .mailbox()
            .next_mailbox_update(account)
            .unwrap()
            .is_none()
    );
    let report = check_mailbox(
        &app,
        &root,
        node.endpoint(),
        node.signing_device(),
        Arc::clone(&catalog),
        &[store],
        store,
        now,
    )
    .await;
    assert_eq!(report.reason, None);
    assert_eq!(report.passed, 63);
    assert_eq!(app.mailbox_providers().unwrap(), original);
    assert!(
        prepare_confirmed_change(
            &app,
            &root,
            node.signing_device(),
            &catalog,
            &[store],
            "yes",
            "en",
            now
        )
        .is_err()
    );
    assert_eq!(app.mailbox_providers().unwrap(), original);
    prepare_confirmed_change(
        &app,
        &root,
        node.signing_device(),
        &catalog,
        &[store],
        CONFIRM_EN,
        "en",
        now,
    )
    .unwrap();
    app.configure_mailbox_providers((*catalog).clone(), vec![store])
        .unwrap();
    let mut prior = app
        .store()
        .mailbox()
        .mailbox_check(account, store)
        .unwrap()
        .unwrap();
    // Exercise the rate boundary without sleeping in a protocol integration test.
    prior.started_at = now.saturating_sub(60_001);
    app.store().mailbox().save_mailbox_check(&prior).unwrap();
    resume(&app, &root, node.endpoint(), node.signing_device(), now)
        .await
        .unwrap();
    let owner = app
        .store()
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap();
    assert_eq!(owner.row().own_authority.decode().unwrap().routes.len(), 1);
    for old in &original {
        assert_eq!(
            app.store()
                .mailbox()
                .store_control(account, *old)
                .unwrap()
                .unwrap()
                .roster
                .decode()
                .unwrap()
                .ext
                .closed,
            Some(true)
        );
    }
    let mut fetch = super::super::account_fetch::AccountMailboxFetch::new(
        Arc::clone(&app),
        account,
        node.shared_signing_device(),
    );
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            fetch.opportunity(node.endpoint(), true).await.unwrap();
            if original.iter().all(|store| {
                let roster = app
                    .store()
                    .mailbox()
                    .store_control(account, *store)
                    .unwrap()
                    .unwrap()
                    .roster
                    .decode()
                    .unwrap();
                app.store()
                    .mailbox()
                    .closed_mailbox_read(
                        account,
                        node.identity().device_id(),
                        *store,
                        roster.revision,
                    )
                    .unwrap()
            }) {
                break;
            }
        }
    })
    .await
    .unwrap();
    // Returning uses another successful round trip and another typed confirmation.
    for provider in &original {
        let report = check_mailbox(
            &app,
            &root,
            node.endpoint(),
            node.signing_device(),
            Arc::clone(&catalog),
            &original,
            *provider,
            hub_core::time::unix_now_ms_saturating(),
        )
        .await;
        assert_eq!(report.reason, None);
        assert_eq!(report.passed, 63);
    }
    let now = hub_core::time::unix_now_ms_saturating();
    prepare_confirmed_change(
        &app,
        &root,
        node.signing_device(),
        &catalog,
        &original,
        CONFIRM_TR,
        "tr",
        now,
    )
    .unwrap();
    app.configure_mailbox_providers((*catalog).clone(), original.clone())
        .unwrap();
    assert!(
        resume(&app, &root, node.endpoint(), node.signing_device(), now)
            .await
            .is_err()
    );
    for provider in &original {
        let staged = app
            .store()
            .mailbox()
            .store_control(account, *provider)
            .unwrap()
            .unwrap()
            .roster
            .decode()
            .unwrap();
        assert_eq!(staged.ext.provisional, Some(true));
    }
    let current = app
        .store()
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap();
    assert_eq!(
        current.row().own_authority.decode().unwrap().routes.len(),
        1
    );
    for provider in &original {
        let mut prior = app
            .store()
            .mailbox()
            .mailbox_check(account, *provider)
            .unwrap()
            .unwrap();
        prior.started_at = now.saturating_sub(60_001);
        app.store().mailbox().save_mailbox_check(&prior).unwrap();
    }
    resume(&app, &root, node.endpoint(), node.signing_device(), now)
        .await
        .unwrap();
    assert_eq!(app.mailbox_providers().unwrap(), original);
    for provider in &original {
        let applied = app
            .store()
            .mailbox()
            .store_control(account, *provider)
            .unwrap()
            .unwrap()
            .roster
            .decode()
            .unwrap();
        assert_eq!(applied.ext.provisional, Some(false));
    }
    // Crash after remote cleanup but before its local checkpoint, then change the draft.
    let mut interrupted = app
        .store()
        .mailbox()
        .mailbox_check(account, store)
        .unwrap()
        .unwrap();
    interrupted.cleanup_pending = true;
    app.store()
        .mailbox()
        .save_mailbox_check(&interrupted)
        .unwrap();
    let cleanup_report = check_mailbox(
        &app,
        &root,
        node.endpoint(),
        node.signing_device(),
        Arc::clone(&catalog),
        &[store, original[0]],
        store,
        hub_core::time::unix_now_ms_saturating(),
    )
    .await;
    assert!(cleanup_report.reason.is_some());
    let cleaned = app
        .store()
        .mailbox()
        .mailbox_check(account, store)
        .unwrap()
        .unwrap();
    assert!(!cleaned.cleanup_pending);
    assert_eq!(cleaned.passed, 0);
    assert_eq!(app.mailbox_providers().unwrap(), original);
    let closed_home = app
        .store()
        .mailbox()
        .store_control(account, store)
        .unwrap()
        .unwrap()
        .roster
        .decode()
        .unwrap();
    assert_eq!(closed_home.ext.closed, Some(true));
    // A phone that missed the active home route can still resolve its last read from DeviceSync.
    let phone_catalog = MailboxCatalog::default()
        .with_account_roster(account, &closed_home)
        .unwrap();
    let route = phone_catalog.route(store).unwrap();
    assert_eq!(route.endpoints().len(), 1);
    assert_eq!(
        route.endpoints()[0].as_bytes(),
        &home.endpoint_addr().id.as_bytes()[..]
    );
    assert!(phone_catalog.source_entries().is_empty());
    node.shutdown().await;
    home.shutdown().await.unwrap();
    defaults.shutdown().await;
}

#[tokio::test]
async fn failed_provider_check_cannot_confirm_or_queue_a_friend_update() {
    let defaults = CurrentService::new(None).await;
    let (_dir, app, node, root) = fresh_account().await;
    defaults.bootstrap(&app, &node, &root).await;
    let account = root.root().account_id();
    let catalog = app.mailbox_catalog().unwrap();
    let unknown = StoreId::from_bytes([99; 16]);
    let now = hub_core::time::unix_now_ms_saturating();
    let before = app.mailbox_providers().unwrap();
    let failed = check_mailbox(
        &app,
        &root,
        node.endpoint(),
        node.signing_device(),
        Arc::clone(&catalog),
        &[unknown],
        unknown,
        now,
    )
    .await;
    assert!(failed.reason.is_some());
    assert_ne!(failed.passed, 63);
    assert!(
        prepare_confirmed_change(
            &app,
            &root,
            node.signing_device(),
            &catalog,
            &[unknown],
            CONFIRM_EN,
            "en",
            now
        )
        .is_err()
    );
    assert!(
        app.store()
            .mailbox()
            .next_mailbox_update(account)
            .unwrap()
            .is_none()
    );
    assert_eq!(app.mailbox_providers().unwrap(), before);
    node.shutdown().await;
    defaults.shutdown().await;
}

/// A storage error is not proof that the contact has no ticket: the update stays queued instead
/// of being discarded, unlike the genuinely absent ticket.
#[test]
fn a_ticket_read_error_is_not_an_absent_ticket() {
    let none: MailboxResult<Option<hub_store::mailbox::tickets::TicketState>> = Ok(None);
    assert!(!ticket_is_present(none).unwrap());
    assert!(matches!(
        ticket_is_present(Err(MailboxError::StateChanged)),
        Err(MailboxError::StateChanged)
    ));
}

/// A transient local failure is not the peer's fault: the queued update waits for the next pass
/// instead of being discarded for good.
#[test]
fn a_transient_friend_update_failure_keeps_the_job() {
    let dir = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(dir.path())).unwrap();
    let account = hub_core::ids::AccountId::from_bytes([1; 32]);
    let job = hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate {
        account,
        peer: hub_core::ids::AccountId::from_bytes([2; 32]),
        generation: 1,
        logical: hub_core::ids::DeliveryId::from_bytes([2; 16]),
        seed: [2; 32],
        created_at: 1,
        staged: false,
        ext: Default::default(),
    };
    for error in [
        super::super::tickets::TicketIssueError::Repository(MailboxError::PendingAuthority),
        super::super::tickets::TicketIssueError::Repository(MailboxError::Capacity(
            hub_store::mailbox::MailboxPool::Metadata,
        )),
        super::super::tickets::TicketIssueError::Crypto(hub_crypto::CryptoError::InvalidSignature),
    ] {
        app.store()
            .mailbox()
            .queue_mailbox_updates_for_test(std::slice::from_ref(&job))
            .unwrap();
        assert!(skip_peer_update(&app, &job, error).is_err());
        assert!(
            app.store().mailbox().next_mailbox_update(account).unwrap() == Some(job.clone()),
            "a transient failure keeps the job"
        );
        app.store().mailbox().discard_mailbox_update(&job).unwrap();
    }
}

/// MC-1: a friend update that fails for its own peer leaves the queue, so the next friend's is
/// not held behind it; a storage-side failure keeps it for the next pass.
#[test]
fn a_peer_failure_skips_its_update_and_a_storage_failure_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(dir.path())).unwrap();
    let account = hub_core::ids::AccountId::from_bytes([1; 32]);
    let job = |peer: u8| hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate {
        account,
        peer: hub_core::ids::AccountId::from_bytes([peer; 32]),
        generation: 1,
        logical: hub_core::ids::DeliveryId::from_bytes([peer; 16]),
        seed: [peer; 32],
        created_at: 1,
        staged: false,
        ext: Default::default(),
    };
    let (first, second) = (job(2), job(3));
    app.store()
        .mailbox()
        .queue_mailbox_updates_for_test(&[first.clone(), second.clone()])
        .unwrap();
    assert!(
        skip_peer_update(
            &app,
            &first,
            super::super::tickets::TicketIssueError::Repository(MailboxError::StateChanged),
        )
        .is_err()
    );
    assert!(
        app.store().mailbox().next_mailbox_update(account).unwrap() == Some(first.clone()),
        "a storage-side failure keeps the job"
    );
    skip_peer_update(
        &app,
        &first,
        super::super::tickets::TicketIssueError::Repository(MailboxError::InvalidInput(
            "reply grant is revoked",
        )),
    )
    .unwrap();
    assert!(
        app.store().mailbox().next_mailbox_update(account).unwrap() == Some(second),
        "the next friend's update is next"
    );
}

/// MC-6 (B2): a switch must re-issue the reply grants for a pending request this account sent
/// and re-send that request with a fresh reply ticket, because the peer holds no contact ticket
/// to carry an ordinary provider update.
#[tokio::test]
async fn a_switch_renews_a_pending_sent_request_onto_the_new_stores() {
    use hub_core::{
        codec::CanonicalBytes,
        friend::FriendDisplayName,
        mailbox::{grants::GrantKind, request::RequestPlain},
        wire::ContactState,
    };
    use hub_net::mailbox_probe::StorePin;

    let defaults = CurrentService::pair().await;
    let (_alice_dir, app, node, root) = fresh_account().await;
    defaults.bootstrap(&app, &node, &root).await;
    let account = root.root().account_id();
    let (_bob_dir, bob, bob_node, bob_root) = fresh_account().await;
    defaults.bootstrap(&bob, &bob_node, &bob_root).await;
    let bob_account = bob_root.root().account_id();
    assert!(
        app.store()
            .mailbox()
            .discovery_publication_confirmed(account)
            .unwrap()
    );
    let now = hub_core::time::unix_now_ms_saturating();
    // Install the peer's verified authority, card and mailbox discovery from the same real
    // service, not a fabricated request capability.
    let authority = bob.current_manifest_authority(bob_account).unwrap();
    crate::friend_test_support::install_peer_authority(&app, bob_account, authority.operations());
    let bob_card = bob.prepared_local_hub_card(now).unwrap().unwrap();
    crate::friend_test_support::install_peer_card(&app, bob_card.card(), authority.operations());
    let bob_catalog = bob.mailbox_catalog().unwrap();
    let discovery =
        crate::mailbox::codes::own_discovery(bob.store(), bob_account, "Bob", |store| {
            bob_catalog.pin(store).map(|pin| pin.service_key())
        })
        .unwrap();
    let app_catalog = app.mailbox_catalog().unwrap();
    app.store()
        .mailbox()
        .cache_request_discovery(
            account,
            &CanonicalBytes::from_value(&discovery).unwrap(),
            |store| app_catalog.pin(store).map(|pin| pin.service_key()),
        )
        .unwrap();
    let local_card = node.prepare_local_hub_card(&app, now).unwrap();
    let authored = app
        .friend_authoring()
        .request(
            node.signing_device(),
            app.current_manifest_authority(account).unwrap(),
            local_card.card(),
            bob_card.card(),
            FriendDisplayName::new("Alice".to_owned()).unwrap(),
            now,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    let old_id = *authored.request_id.as_bytes();
    assert!(
        app.store()
            .mailbox()
            .load_ticket(account, bob_account)
            .unwrap()
            .is_none(),
        "a pending outgoing request installs no peer ticket"
    );

    // Move the account to two newly hosted stores, as an attended provider switch does.
    let (new_a_dir, new_b_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (new_a, new_b) = (StoreId::from_bytes([81; 16]), StoreId::from_bytes([82; 16]));
    let home_a = HostedService::start(
        Arc::new(HostIdentity::open(new_a_dir.path(), new_a).unwrap()),
        ServeOptions {
            mode: hub_net::EndpointMode::LocalOnly,
            cache_bytes: 8 * 1024 * 1024,
            ..ServeOptions::default()
        },
    )
    .await
    .unwrap();
    let home_b = HostedService::start(
        Arc::new(HostIdentity::open(new_b_dir.path(), new_b).unwrap()),
        ServeOptions {
            mode: hub_net::EndpointMode::LocalOnly,
            cache_bytes: 8 * 1024 * 1024,
            ..ServeOptions::default()
        },
    )
    .await
    .unwrap();
    let lookup = iroh::address_lookup::memory::MemoryLookup::new();
    lookup.add_endpoint_info(home_a.endpoint_addr());
    lookup.add_endpoint_info(home_b.endpoint_addr());
    node.endpoint().address_lookup().unwrap().add(lookup);
    let mut entries = app.mailbox_catalog().unwrap().source_entries().to_vec();
    for (store, home) in [(new_a, &home_a), (new_b, &home_b)] {
        entries.push((
            StorePin::configured(store, home.service().service_key()),
            CanonicalBytes::from_value(&home.service().catalog_entry().unwrap()).unwrap(),
        ));
    }
    let catalog = Arc::new(MailboxCatalog::from_configuration(entries).unwrap().catalog);
    let providers = vec![new_a, new_b];
    for provider in &providers {
        let report = check_mailbox(
            &app,
            &root,
            node.endpoint(),
            node.signing_device(),
            Arc::clone(&catalog),
            &providers,
            *provider,
            hub_core::time::unix_now_ms_saturating(),
        )
        .await;
        assert_eq!(report.reason, None);
        assert_eq!(report.passed, 63);
    }
    // Exercise the rate boundary without sleeping in a protocol integration test.
    for provider in &providers {
        let mut prior = app
            .store()
            .mailbox()
            .mailbox_check(account, *provider)
            .unwrap()
            .unwrap();
        prior.started_at = hub_core::time::unix_now_ms_saturating().saturating_sub(60_001);
        app.store().mailbox().save_mailbox_check(&prior).unwrap();
    }
    let now = hub_core::time::unix_now_ms_saturating();
    prepare_confirmed_change(
        &app,
        &root,
        node.signing_device(),
        &catalog,
        &providers,
        CONFIRM_EN,
        "en",
        now,
    )
    .unwrap();
    app.configure_mailbox_providers((*catalog).clone(), providers.clone())
        .unwrap();
    resume(&app, &root, node.endpoint(), node.signing_device(), now)
        .await
        .unwrap();
    // Publish the switched discovery on the new stores, as the account publication runtime does,
    // before the queued switch update may run.
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let now = hub_core::time::unix_now_ms_saturating();
            let card = node.prepare_local_hub_card(&app, now).unwrap();
            let published = node.publish_local_hub_card(&app, &card, now).await.is_ok();
            let repo = app.store().mailbox();
            let complete = providers.iter().all(|store| {
                [
                    hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
                    hub_core::mailbox::records::RecordKind::REQUEST_POLICY,
                    hub_core::mailbox::records::RecordKind::RECOVERY,
                ]
                .into_iter()
                .all(|kind| {
                    let job = hub_store::mailbox::restore::publication_job(
                        account,
                        node.identity().device_id(),
                        node.identity().device_generation(),
                        *store,
                        kind,
                    );
                    repo.current_publication(account, job)
                        .unwrap()
                        .is_some_and(|publication| {
                            publication.published()
                                && repo.publication_source_current(&publication).unwrap()
                        })
                })
            });
            if published && complete {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        app.store()
            .mailbox()
            .discovery_publication_confirmed(account)
            .unwrap()
    );

    let job = app
        .store()
        .mailbox()
        .next_mailbox_update(account)
        .unwrap()
        .expect("the pending outgoing request learns the new stores through a job");
    assert_eq!(job.peer, bob_account);
    // Reply grants exist on both new stores before the request is re-sent.
    let image = app
        .store()
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap();
    let secret = hub_crypto::mailbox::MailboxSecret::from_bytes(image.row().mrs.into());
    for provider in &providers {
        let roster = app
            .store()
            .mailbox()
            .store_control(account, *provider)
            .unwrap()
            .unwrap()
            .roster
            .decode()
            .unwrap();
        let id = secret
            .grant_id(*provider, roster.allocation, bob_account)
            .unwrap();
        let update = app
            .store()
            .mailbox()
            .own_grant_decision(account, *provider, GrantKind::WRITE, id)
            .unwrap()
            .expect("a reply grant decision exists on the new store");
        let grant = hub_core::codec::decode_canonical_body::<hub_core::mailbox::grants::Grant>(
            update.decode().unwrap().payload.as_slice(),
        )
        .unwrap();
        assert_eq!(grant.state, hub_core::mailbox::grants::GrantState::ACTIVE);
    }

    assert!(
        pending_sent_request_for(&app, account, bob_account).unwrap(),
        "the switch job names a pending request this account sent"
    );
    stage_friend_update(
        &app,
        node.signing_device(),
        hub_core::time::unix_now_ms_saturating().saturating_add(1_000),
    )
    .unwrap();
    assert!(
        app.store()
            .mailbox()
            .next_mailbox_update(account)
            .unwrap()
            .is_none(),
        "the renewed request replaced the provider-update job"
    );
    let old = app
        .store()
        .mailbox()
        .request_intent(account, old_id)
        .unwrap()
        .expect("the withdrawn intent stays as its canceled record");
    assert_eq!(
        old.phase,
        hub_core::mailbox::storage_types::client_request::RequestIntentPhase::CANCELLED,
        "the old request is withdrawn, not left to send into the closed stores"
    );
    let (view, _) = app.friend_view(account, crate::SettleWait::Wait).unwrap();
    let contact = view
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == bob_account)
        .unwrap();
    assert_eq!(contact.state, ContactState::PENDING);
    let new_id = *contact.request_id.unwrap().as_bytes();
    assert_ne!(new_id, old_id);
    let new_intent = app
        .store()
        .mailbox()
        .request_intent(account, new_id)
        .unwrap()
        .expect("the renewed request is queued for sending");
    assert_eq!(
        new_intent.phase,
        hub_core::mailbox::storage_types::client_request::RequestIntentPhase::OPEN
    );
    assert!(
        !new_intent.destinations.is_empty(),
        "the renewed request has its recipient-store copies"
    );
    let node_id = contact.requested.as_ref().unwrap().event_id;
    let exact = app
        .store()
        .relationships()
        .requested_node(account, bob_account, node_id)
        .unwrap()
        .unwrap();
    let request: RequestPlain = exact.decode().unwrap();
    let stores: std::collections::BTreeSet<StoreId> = request
        .mailbox()
        .unwrap()
        .reply_ticket
        .decode()
        .unwrap()
        .stores
        .as_slice()
        .iter()
        .map(|grant| grant.decode().unwrap().store_id)
        .collect();
    assert_eq!(stores, providers.into_iter().collect());
    bob_node.shutdown().await;
    node.shutdown().await;
    home_a.shutdown().await.unwrap();
    home_b.shutdown().await.unwrap();
    defaults.shutdown().await;
}

fn update_job(
    account: AccountId,
    peer: AccountId,
    generation: u32,
    created_at: u64,
) -> hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate {
    let mut logical = [0; 16];
    logical.copy_from_slice(&peer.as_bytes()[..16]);
    hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdate {
        account,
        peer,
        generation,
        logical: hub_core::ids::DeliveryId::from_bytes(logical),
        seed: [peer.as_bytes()[31]; 32],
        created_at,
        staged: false,
        ext: Default::default(),
    }
}

/// A missing friend update must return before the authority discovery verification.
#[test]
fn no_friend_update_job_does_not_read_discovery_authority() {
    let fixture = hub_store::mailbox::test_support::Fixture::new();
    let app = HubApp::from_shared_store(Arc::new(fixture.store));
    let _ = take_discovery_checks_for_test();
    stage_friend_update(
        &app,
        &fixture.local.device,
        hub_core::time::unix_now_ms_saturating(),
    )
    .unwrap();
    assert_eq!(take_discovery_checks_for_test(), 0);
}

/// With a queued job, unconfirmed publication, a blocked peer and pacing keep their gates.
#[tokio::test]
async fn a_friend_update_job_keeps_its_publication_block_and_readiness_gates() {
    let (_dir, bare, bare_node, _root) = fresh_account().await;
    let bare_account = bare_node.identity().account_id();
    let bare_job = update_job(
        bare_account,
        AccountId::from_bytes([92; 32]),
        1,
        hub_core::time::unix_now_ms_saturating(),
    );
    bare.store()
        .mailbox()
        .queue_mailbox_updates_for_test(std::slice::from_ref(&bare_job))
        .unwrap();
    assert!(
        !bare
            .store()
            .mailbox()
            .discovery_publication_confirmed(bare_account)
            .unwrap()
    );
    let _ = take_discovery_checks_for_test();
    stage_friend_update(
        &bare,
        bare_node.signing_device(),
        hub_core::time::unix_now_ms_saturating(),
    )
    .unwrap();
    assert_eq!(take_discovery_checks_for_test(), 1);
    assert!(
        bare.store()
            .mailbox()
            .next_mailbox_update(bare_account)
            .unwrap()
            == Some(bare_job)
    );
    bare_node.shutdown().await;

    let service = CurrentService::new(None).await;
    let (_dir, app, node, root) = fresh_account().await;
    service.bootstrap(&app, &node, &root).await;
    let account = node.identity().account_id();
    assert!(
        app.store()
            .mailbox()
            .discovery_publication_confirmed(account)
            .unwrap()
    );
    let generation = app
        .store()
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap()
        .row()
        .authority_epoch;
    let now = hub_core::time::unix_now_ms_saturating();

    let blocked_peer = AccountId::from_bytes([93; 32]);
    let blocked_job = update_job(account, blocked_peer, generation, now);
    app.store()
        .mailbox()
        .queue_mailbox_updates_for_test(std::slice::from_ref(&blocked_job))
        .unwrap();
    app.friend_private_decisions()
        .block(node.signing_device(), blocked_peer, now)
        .unwrap();
    assert!(
        app.store()
            .account_block(account, blocked_peer)
            .unwrap()
            .is_some(),
        "the blocked peer stands in the block index"
    );
    stage_friend_update(&app, node.signing_device(), now).unwrap();
    assert!(
        app.store()
            .mailbox()
            .next_mailbox_update(account)
            .unwrap()
            .is_none(),
        "a blocked peer's update is discarded"
    );

    let paced_peer = AccountId::from_bytes([94; 32]);
    let paced_job = update_job(account, paced_peer, generation, now);
    app.store()
        .mailbox()
        .queue_mailbox_updates_for_test(std::slice::from_ref(&paced_job))
        .unwrap();
    app.store()
        .mailbox()
        .pace_mailbox_updates_for_test(account, generation, now + 1)
        .unwrap();
    assert!(
        !app.store()
            .mailbox()
            .mailbox_update_ready(account, generation, now)
            .unwrap(),
        "the paced generation is not ready yet"
    );
    stage_friend_update(&app, node.signing_device(), now).unwrap();
    assert!(
        app.store().mailbox().next_mailbox_update(account).unwrap() == Some(paced_job),
        "a paced update waits in the queue"
    );
    node.shutdown().await;
    service.shutdown().await;
}

/// MC-6 (B2): a switch tells an accepted contact and a request this account sent; an incoming
/// request nobody answered gets no job, so no grant.
#[test]
fn a_switch_informs_sent_requests_but_not_unanswered_incoming_ones() {
    use hub_core::{
        bounded::BoundedVec,
        ids::{AccountId, ManifestId, RelationshipEventId},
        view::{ContactView, RelationshipEventProvenance},
        wire::{ContactState, WireVersion},
    };
    let (account, peer) = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let contact = |state, requester: Option<AccountId>| ContactView {
        version: WireVersion::new(),
        peer_account: peer,
        state,
        request_id: None,
        requested: requester.map(|event_account| RelationshipEventProvenance {
            version: WireVersion::new(),
            event_id: RelationshipEventId::from_bytes([3; 32]),
            event_account,
            author_manifest_id: ManifestId::from_bytes([4; 32]),
            governance_heads: BoundedVec::new(Vec::new()).unwrap(),
            freeze_governance_ids: BoundedVec::new(Vec::new()).unwrap(),
        }),
        accepted: None,
        private_policy_operation_id: None,
    };
    assert!(switch_informs(
        &contact(ContactState::ACCEPTED, None),
        account
    ));
    assert!(switch_informs(
        &contact(ContactState::PENDING, Some(account)),
        account
    ));
    assert!(!switch_informs(
        &contact(ContactState::PENDING, Some(peer)),
        account
    ));
    assert!(!switch_informs(
        &contact(ContactState::PENDING, None),
        account
    ));
    assert!(!switch_informs(
        &contact(ContactState::IGNORED, Some(account)),
        account
    ));
}
