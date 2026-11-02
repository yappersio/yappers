//! A sibling pointer change resolves both unsent and activated app candidates after a crash.
use super::scripted::{Fault, Host};
use super::*;
async fn case(activated: bool) {
    let host = Host::new().await;
    let (directory, app, node) = host.account().await;
    let (_sibling_directory, sibling, _) =
        crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    host.configure(&sibling);
    let sibling_node = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(sibling_node.endpoint());
    let now = hub_core::time::unix_now_ms_saturating();
    let device = node.shared_signing_device();
    let card = node.prepare_local_hub_card(&app, now).unwrap();
    let first = materialize::fresh(app.store(), &device, card.card()).unwrap();
    let second_card = sibling_node.prepare_local_hub_card(&sibling, now).unwrap();
    let second = materialize::fresh(
        sibling.store(),
        &sibling_node.shared_signing_device(),
        second_card.card(),
    )
    .unwrap();
    let (higher, lower) = if first.plaintext_hash().unwrap() > second.plaintext_hash().unwrap() {
        (first, second)
    } else {
        (second, first)
    };
    let resources = app
        .mailbox_resources
        .get(node.identity().account_id())
        .unwrap();
    let mut opportunity = resources.fetch.begin().unwrap();
    let (_, mut routes, _, _) = routes::gather(
        &app.shared_store(),
        &app.mailbox_catalog().unwrap(),
        &resources,
        node.endpoint(),
        &device,
        materialize::targets(app.store(), &device, card.card(), now).unwrap(),
        &mut opportunity,
        now,
    )
    .await
    .unwrap();
    let route = routes.remove(0);
    let candidate = route
        .target
        .persist(
            app.store(),
            &device,
            &higher,
            Some(&route.current.as_ref().unwrap().head.decode().unwrap()),
            now,
        )
        .unwrap();
    let job = candidate.job();
    let exact = app
        .store()
        .mailbox()
        .publication_page(&candidate, 0)
        .unwrap();
    if activated {
        host.script.lock().unwrap().fault = Fault::AfterPut;
        assert!(
            super::super::upload::turn(
                &app.shared_store(),
                &resources,
                &mut opportunity,
                &route.connection,
                candidate
            )
            .await
            .is_err()
        );
    } else {
        assert!(
            host.script
                .lock()
                .unwrap()
                .puts
                .iter()
                .all(|put| put.head != exact.head)
        );
    }
    drop(opportunity);
    drop(route);
    drop(resources);
    // The sibling publishes the smaller genuine prefix, preserving the complete same governance.
    let sibling_resources = sibling
        .mailbox_resources
        .get(sibling_node.identity().account_id())
        .unwrap();
    let mut opportunity = sibling_resources.fetch.begin().unwrap();
    let (_, mut routes, _, _) = routes::gather(
        &sibling.shared_store(),
        &sibling.mailbox_catalog().unwrap(),
        &sibling_resources,
        sibling_node.endpoint(),
        &sibling_node.shared_signing_device(),
        materialize::targets(
            sibling.store(),
            &sibling_node.shared_signing_device(),
            second_card.card(),
            now,
        )
        .unwrap(),
        &mut opportunity,
        now,
    )
    .await
    .unwrap();
    let route = routes.remove(0);
    let replacement = route
        .target
        .persist(
            sibling.store(),
            &sibling_node.shared_signing_device(),
            &lower,
            Some(&route.current.as_ref().unwrap().head.decode().unwrap()),
            now,
        )
        .unwrap();
    assert!(
        super::super::upload::turn(
            &sibling.shared_store(),
            &sibling_resources,
            &mut opportunity,
            &route.connection,
            replacement
        )
        .await
        .unwrap()
        .0
    );
    drop(opportunity);
    host.script.lock().unwrap().puts.clear();
    let (app, node) = super::crash::reopen(app, node, directory.path(), &host).await;
    let report = turn(&app, &node).await;
    assert_eq!(report.published, 1);
    assert_eq!(report.authority_pages, 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert_eq!(
        locator(&app).decode().unwrap().plaintext_hash,
        lower.plaintext_hash().unwrap()
    );
    let resolved = app
        .store()
        .mailbox()
        .durable_publication(node.identity().account_id(), job)
        .unwrap()
        .unwrap();
    assert_eq!(resolved.dead(), !activated);
    assert_eq!(resolved.published(), activated);
    assert!(resolved.head() == &exact.head);
    let resources = app
        .mailbox_resources
        .get(node.identity().account_id())
        .unwrap();
    let connections = AccountMailboxConnections::with_account_resources(
        node.identity().account_id(),
        app.shared_store(),
        node.shared_signing_device(),
        app.mailbox_catalog().unwrap(),
        &resources,
        false,
    );
    let mut opportunity = resources.fetch.begin().unwrap();
    let connection = connections
        .connect_configured_slot(
            opportunity.deadline(),
            &mut opportunity,
            node.endpoint(),
            host.service.store_id(),
            None,
            now,
            &mut OsEntropy,
        )
        .await
        .unwrap();
    let replay = connection
        .publish_record(&mut opportunity, [251; 16], &exact)
        .await;
    if activated {
        assert!(replay.unwrap().complete);
    } else {
        assert!(replay.is_err());
    }
    assert_eq!(
        connection
            .owned_record(
                &mut opportunity,
                hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
                None,
                0
            )
            .await
            .unwrap()
            .head
            .decode()
            .unwrap()
            .plaintext_hash,
        lower.plaintext_hash().unwrap()
    );
    assert_eq!(
        locator(&app).decode().unwrap().plaintext_hash,
        lower.plaintext_hash().unwrap()
    );
    drop(opportunity);
    app.mailbox_resources.close_from(node.endpoint().id());
    sibling
        .mailbox_resources
        .close_from(sibling_node.endpoint().id());
    node.shutdown().await;
    sibling_node.shutdown().await;
    host.shutdown().await;
}
#[tokio::test]
async fn crash_before_the_first_put_and_a_sibling_pointer_move_marks_only_that_candidate_dead() {
    case(false).await;
}
#[tokio::test]
async fn applied_but_retired_replay_confirms_the_candidate_without_selecting_it_as_current() {
    case(true).await;
}
