//! Content/parked-staging cases run through the same hosted classifier boundary.
use super::*;
#[tokio::test]
async fn unknown_critical_start_is_parked_without_puts_on_further_turns() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let plain = stream(&app, &node, true, false);
    let bad = install_stream(&host, &app, &node, None, &plain).await;
    for _ in 0..4 {
        let report = turn(&app, &node).await;
        assert_eq!(report.published, 0);
        assert!(!report.authority_changed);
        assert!(host.script.lock().unwrap().puts.is_empty());
        assert_eq!(
            host.current(&app, &node)
                .await
                .head
                .decode()
                .unwrap()
                .record_id,
            bad.record_id
        );
    }
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
#[tokio::test]
async fn forged_start_with_verified_head_and_matching_digest_is_superseded_once() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let plain = stream(&app, &node, false, true);
    install_stream(&host, &app, &node, None, &plain).await;
    assert_eq!(turn(&app, &node).await.published, 1);
    for _ in 0..3 {
        assert_eq!(turn(&app, &node).await.authority_pages, 0);
    }
    assert_eq!(host.script.lock().unwrap().puts.len(), 1);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
#[tokio::test]
async fn a_valid_download_with_an_unverifiable_head_is_never_adopted_or_relayed() {
    unverified_head_case(false).await;
}
#[tokio::test]
async fn an_unverifiable_head_does_not_prevent_publishing_a_strict_governance_superset() {
    unverified_head_case(true).await;
}
async fn unverified_head_case(advance: bool) {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let selected = locator(&app);
    let plain = stream(&app, &node, false, false);
    let head = install_stream(&host, &app, &node, None, &plain).await;
    let mut reply = host.current(&app, &node).await;
    let mut unverified = head.clone();
    unverified.signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    reply.head = CanonicalBytes::from_value(&unverified).unwrap();
    host.script.lock().unwrap().fault = super::scripted::Fault::Current(Some(reply));
    for _ in 0..3 {
        assert_eq!(turn(&app, &node).await.published, 0);
    }
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert!(locator(&app) == selected);
    let anchor = hub_store::mailbox::restore::publication_job(
        node.identity().account_id(),
        node.identity().device_id(),
        node.identity().device_generation(),
        host.service.store_id(),
        hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
    );
    assert!(
        app.store()
            .mailbox()
            .publication_for_record(node.identity().account_id(), anchor, head.record_id)
            .unwrap()
            .is_none()
    );
    if advance {
        let (_paired, sibling, _) =
            crate::paired_account_test_support::join(&app, &VaultPassword::new(ACCOUNT_PASSWORD))
                .await;
        drop(sibling);
        for _ in 0..4 {
            let report = turn(&app, &node).await;
            assert_eq!(
                report.published, 0,
                "a forged current head cannot confirm selection"
            );
            if !host.script.lock().unwrap().puts.is_empty() {
                break;
            }
        }
        let script = host.script.lock().unwrap();
        assert_eq!(script.puts.len(), 1);
        let replacement = script.puts[0].head.decode().unwrap();
        assert_ne!(replacement.record_id, head.record_id);
        assert_ne!(replacement.plaintext_hash, head.plaintext_hash);
    }
    host.script.lock().unwrap().fault = super::scripted::Fault::Pass;
    assert_eq!(turn(&app, &node).await.published, 1);
    assert_eq!(turn(&app, &node).await.authority_pages, 0);
    assert_eq!(host.script.lock().unwrap().puts.len(), usize::from(advance));
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn replacing_a_parked_unknown_with_unreadable_current_does_not_leak_its_staging() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let plain = stream(&app, &node, true, false);
    let unknown = install_stream(&host, &app, &node, None, &plain).await;
    assert_eq!(turn(&app, &node).await.published, 0);
    let job = super::super::source::download_job(
        node.identity().account_id(),
        host.service.store_id(),
        &unknown.record_id,
    );
    assert!(
        app.store()
            .mailbox()
            .record_progress(node.identity().account_id(), job)
            .unwrap()
            .is_some()
    );
    install_stream(&host, &app, &node, Some([242; 32]), &[255; 128]).await;
    let report = turn(&app, &node).await;
    assert!(report.owner_sync_needed);
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert!(
        app.store()
            .mailbox()
            .record_progress(node.identity().account_id(), job)
            .unwrap()
            .is_none()
    );
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
