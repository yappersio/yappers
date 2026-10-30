//! Exact pinned identity and complete governance dominate replayed selector counters.
use super::scripted::{Fault, Host};
use super::*;
#[tokio::test]
async fn a_genuine_record_swapped_under_the_pinned_candidate_id_never_confirms_or_replaces_it() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let selected = locator(&app);
    let (_paired, sibling, _) =
        crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    drop(sibling);
    host.script.lock().unwrap().fault = Fault::BeforePut;
    assert_eq!(turn(&app, &node).await.published, 0);
    let genuine = host.current(&app, &node).await;
    {
        let mut script = host.script.lock().unwrap();
        script.puts.clear();
        script.fault = Fault::Pinned(genuine);
    }
    for _ in 0..3 {
        assert_eq!(turn(&app, &node).await.published, 0);
    }
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert!(locator(&app) == selected);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
#[tokio::test]
async fn an_authentic_older_snapshot_with_an_inflated_counter_cannot_roll_back_current_authority() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let mut older = host.current(&app, &node).await;
    let (_paired, sibling, _) =
        crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    drop(sibling);
    assert_eq!(turn(&app, &node).await.published, 1);
    let selected = locator(&app);
    let genuine = host.current(&app, &node).await;
    let now = hub_core::time::unix_now_ms_saturating();
    let card = node.prepare_local_hub_card(&app, now).unwrap();
    let device = node.shared_signing_device();
    let target = materialize::targets(app.store(), &device, card.card(), now)
        .unwrap()
        .remove(0);
    let mut head = older.head.decode().unwrap();
    head.revision = 10_000;
    older.head = CanonicalBytes::from_value(
        &target
            .slot
            .sign_record_head(target.service, target.allocation, head)
            .unwrap(),
    )
    .unwrap();
    {
        let mut script = host.script.lock().unwrap();
        script.puts.clear();
        script.fault = Fault::Current(Some(older));
    }
    for _ in 0..3 {
        let report = turn(&app, &node).await;
        assert!(!report.authority_changed);
        assert_eq!(report.published, 0);
        assert!(locator(&app) == selected);
    }
    {
        let script = host.script.lock().unwrap();
        assert_eq!(script.puts.len(), 3);
        assert!(
            script
                .puts
                .iter()
                .all(|put| put.head.decode().unwrap().plaintext_hash
                    == selected.decode().unwrap().plaintext_hash)
        );
    }
    host.script.lock().unwrap().fault = Fault::Pass;
    assert!(host.current(&app, &node).await.head == genuine.head);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
