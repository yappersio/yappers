//! Real local Describe, signup, grant PUT/Get, confirmation and reverse-selection checks.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
use super::*;
use crate::service_test_support::{CurrentService, fresh_account};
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
