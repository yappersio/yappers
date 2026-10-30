//! Restart discovery resumes frozen requests fairly and only for their actual creating device.
//! These use real signed requests and the production selection/eligibility modules, with no I/O.
#![allow(clippy::unwrap_used)]
use hub_core::{friend::FriendDisplayName, ids::IrohEndpointId};
use hub_store::mailbox::{
    MailboxError,
    test_support::{Entropy, Fixture},
};
#[path = "support/current_account.rs"]
#[allow(
    dead_code,
    reason = "shared real-account fixture also serves consent and discovery tests"
)]
mod current_account;
#[path = "../src/mailbox/requests/eligibility.rs"]
mod eligibility;
#[path = "../src/delivery_retry_runtime/mailbox/selection.rs"]
mod selection;
use current_account::Account;
#[path = "mailbox_request_resume/live_retry.rs"]
mod live_retry;
#[path = "mailbox_request_resume/server.rs"]
mod server;

struct Case {
    alice: Account,
    _bob: Account,
    _carol: Account,
    first: hub_app::AuthoredFriendRequest,
    second: hub_app::AuthoredFriendRequest,
}
impl Case {
    fn new() -> Self {
        Self::at(1000)
    }
    fn at(now: u64) -> Self {
        let alice = Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            11,
        );
        let bob = Account::new(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
            22,
        );
        let carol = Account::new(
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage above",
            33,
        );
        alice.knows(&bob);
        alice.knows(&carol);
        let request = |peer: &Account, marker, now| {
            alice
                .app
                .friend_authoring()
                .request(
                    alice.device.as_ref(),
                    alice.app.current_manifest_authority(alice.id).unwrap(),
                    &alice.card,
                    &peer.card,
                    FriendDisplayName::new("Alice".to_owned()).unwrap(),
                    now,
                    &mut Entropy(marker),
                )
                .unwrap()
        };
        let first = request(&bob, 41, now);
        let second = request(&carol, 51, now + 1000);
        Self {
            alice,
            _bob: bob,
            _carol: carol,
            first,
            second,
        }
    }
    fn select(
        &self,
        after: Option<hub_store::mailbox::requests::RequestOutboxCursor>,
        now: u64,
    ) -> selection::Selection {
        selection::select(
            self.alice.app.store(),
            self.alice.id,
            self.alice.device.device_id(),
            self.alice.device.generation(),
            self.alice.card.unsigned.iroh_endpoint_id,
            after,
            now,
        )
        .unwrap()
    }
}

#[test]
fn uncommitted_first_request_cannot_starve_a_later_frozen_neighbor() {
    let case = Case::new();
    let first = case.select(None, 3000);
    assert_eq!(first.request, Some(*case.first.request_id.as_bytes()));
    assert!(first.more);
    let next = case.select(first.after, 3000);
    assert_eq!(next.request, Some(*case.second.request_id.as_bytes()));
    assert!(!next.more);
    assert_eq!(next.retry_at_ms, None);
    let wrap = case.select(next.after, 3000);
    assert_eq!(wrap.request, None);
    assert!(
        wrap.more,
        "one empty suffix wraps once, without waiting past an earlier retry"
    );
    assert_eq!(case.select(wrap.after, 3000).request, first.request);
    let exact = case
        .first
        .intent
        .destinations
        .as_slice()
        .iter()
        .map(|row| row.decode().unwrap())
        .find(|row| row.store == Fixture::stores()[0])
        .unwrap();
    let selected = eligibility::destination(&case.first.intent, exact.store).unwrap();
    assert_eq!(
        selected.copy,
        exact
            .copy
            .decode()
            .unwrap()
            .header
            .decode()
            .unwrap()
            .copy_id
    );
}

#[test]
fn cancelled_intent_is_retained_but_does_not_hide_a_later_live_request() {
    let case = Case::new();
    case.alice
        .app
        .store()
        .mailbox()
        .cancel_request_intent(case.alice.id, *case.first.request_id.as_bytes())
        .unwrap();
    assert_eq!(
        case.select(None, 3000).request,
        Some(*case.second.request_id.as_bytes())
    );
    assert!(
        case.alice
            .app
            .store()
            .mailbox()
            .request_intent(case.alice.id, *case.first.request_id.as_bytes())
            .unwrap()
            .is_some()
    );
}

#[test]
fn original_deadline_stops_a_request_without_extending_it_or_hiding_its_neighbor() {
    let case = Case::new();
    assert!(case.first.intent.not_after < case.second.intent.not_after);
    assert_eq!(
        case.select(None, case.first.intent.not_after).request,
        Some(*case.second.request_id.as_bytes())
    );
    let ended = case.select(None, case.second.intent.not_after);
    assert_eq!(ended.request, None);
    assert_eq!(ended.retry_at_ms, None);
    assert!(
        !ended.more,
        "a terminal-only page creates no continuation loop"
    );
}

#[test]
fn another_endpoint_or_device_cannot_start_a_restart_scan() {
    let case = Case::new();
    let attempt = |device, endpoint| {
        selection::select(
            case.alice.app.store(),
            case.alice.id,
            device,
            case.alice.device.generation(),
            endpoint,
            None,
            3000,
        )
    };
    assert!(matches!(
        attempt(
            case.alice.device.device_id(),
            IrohEndpointId::from_bytes([99; 32])
        ),
        Err(MailboxError::StateChanged)
    ));
    assert!(matches!(
        attempt(
            case._bob.device.device_id(),
            case.alice.card.unsigned.iroh_endpoint_id
        ),
        Err(MailboxError::StateChanged)
    ));
}

#[tokio::test]
async fn actual_retry_owner_resumes_persisted_requests_after_application_restart() {
    use hub_app::{DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, HubApp};
    use hub_core::mailbox::storage_types::client_request::RequestDeliveryState;
    use std::{sync::Arc, time::Duration};
    let now = hub_core::time::unix_now_ms_saturating();
    let Case {
        alice,
        first,
        second,
        ..
    } = Case::at(now);
    let account = alice.id;
    let saved = [first.intent, second.intent];
    let directory = alice.into_directory();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    // Missing configured transport fails locally; this test observes startup selection without I/O.
    app.configure_mailbox_catalog(hub_net::mailbox_catalog::MailboxCatalog::default())
        .unwrap();
    let node = app
        .unlock_local_device_password(
            &hub_crypto::VaultPassword::new("current-first-contact-fixture"),
            now,
        )
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    for original in &saved {
        app.store()
            .hub_cards()
            .remove_account(original.peer)
            .unwrap();
    }
    let mut runtime = DeliveryRetryRuntime::spawn(
        Arc::clone(&app),
        node.endpoint().clone(),
        node.shared_signing_device(),
        Vec::new(),
        DeliveryRetryRuntimeConfig {
            interval: Duration::from_secs(60),
            ..Default::default()
        },
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), runtime.wait_startup())
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let rows = saved
                .iter()
                .map(|original| {
                    app.store()
                        .mailbox()
                        .request_intent(account, original.request_id)
                        .unwrap()
                        .unwrap()
                })
                .collect::<Vec<_>>();
            if rows.iter().all(|row| {
                row.destinations.as_slice().iter().all(|destination| {
                    destination.decode().unwrap().state == RequestDeliveryState::RETRY
                })
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("startup resumes both requests before the ordinary interval, using one account job");
    runtime.shutdown().await.unwrap();
    node.shutdown().await;
    for original in saved {
        let resumed = app
            .store()
            .mailbox()
            .request_intent(account, original.request_id)
            .unwrap()
            .unwrap();
        assert_eq!(resumed.request.as_bytes(), original.request.as_bytes());
        assert_eq!(resumed.seed, original.seed);
        assert_eq!(resumed.not_after, original.not_after);
        for (before, after) in original
            .destinations
            .as_slice()
            .iter()
            .zip(resumed.destinations.as_slice())
        {
            assert_eq!(
                before.decode().unwrap().copy.as_bytes(),
                after.decode().unwrap().copy.as_bytes()
            );
        }
        assert!(
            app.store()
                .outbox()
                .pending_due_for_route(u64::MAX, account, original.peer, 64)
                .unwrap()
                .is_empty(),
            "requests never become packet outbox deliveries"
        );
    }
}
