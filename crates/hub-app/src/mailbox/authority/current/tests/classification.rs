//! Real store ciphertext distinguishes unreadable access from authenticated rejected content.
use super::scripted::Host;
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    mailbox::{records::RecordHead, requests::RecordPut},
};
pub(super) async fn install_stream(
    host: &Host,
    app: &HubApp,
    node: &LocalDeviceNode,
    key: Option<[u8; 32]>,
    plaintext: &[u8],
) -> RecordHead {
    let previous = host.current(app, node).await.head.decode().unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    let card = node.prepare_local_hub_card(app, now).unwrap();
    let device = node.shared_signing_device();
    let target = materialize::targets(app.store(), &device, card.card(), now)
        .unwrap()
        .remove(0);
    let mut record = [0; 32];
    OsEntropy.fill(&mut record).unwrap();
    let hash = *blake3::hash(plaintext).as_bytes();
    let page = hub_crypto::mailbox::seal_authority_page(
        &key.unwrap_or(target.seal_key),
        &hub_crypto::mailbox::RecordPageContext {
            store: target.service,
            record_id: &record,
            index: 0,
            count: 1,
            plaintext_hash: &hash,
        },
        plaintext,
        &mut OsEntropy,
    )
    .unwrap();
    let mut head = previous.clone();
    head.record_id = record;
    head.expected_current = Some(previous.record_id);
    head.revision += 1;
    head.page_count = 1;
    head.total_bytes = u32::try_from(page.len()).unwrap();
    head.plaintext_hash = hash;
    head.digest = hub_crypto::mailbox::record_digest([page.as_slice()]).unwrap();
    head.publisher_slot =
        hub_crypto::mailbox::slot_id(target.slot.public_key(), target.service).unwrap();
    let head = target
        .slot
        .sign_record_head(target.service, target.allocation, head)
        .unwrap();
    let resources = app
        .mailbox_resources
        .get(node.identity().account_id())
        .unwrap();
    let connections = AccountMailboxConnections::with_account_resources(
        node.identity().account_id(),
        app.shared_store(),
        device,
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
            target.service,
            None,
            now,
            &mut OsEntropy,
        )
        .await
        .unwrap();
    let mut id = [0; 16];
    OsEntropy.fill(&mut id).unwrap();
    assert!(
        connection
            .publish_record(
                &mut opportunity,
                id,
                &RecordPut {
                    head: CanonicalBytes::from_value(&head).unwrap(),
                    page_index: 0,
                    page: BoundedBytes::new(page).unwrap(),
                    retire_previous_day: target.retire_previous_day,
                    ext: Default::default(),
                }
            )
            .await
            .unwrap()
            .complete
    );
    host.script.lock().unwrap().puts.clear();
    head
}
#[tokio::test]
async fn authentic_digest_with_unreadable_page_zero_never_supersedes() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let bad = install_stream(&host, &app, &node, Some([93; 32]), &[255; 128]).await;
    for _ in 0..3 {
        let report = turn(&app, &node).await;
        assert_eq!(report.published, 0);
        assert!(!report.authority_changed);
        assert!(report.owner_sync_needed);
        assert!(host.script.lock().unwrap().puts.is_empty());
        assert_eq!(
            host.current(&app, &node)
                .await
                .head
                .decode()
                .unwrap()
                .plaintext_hash,
            bad.plaintext_hash
        );
    }
    let now = hub_core::time::unix_now_ms_saturating();
    let card = node.prepare_local_hub_card(&app, now).unwrap();
    let error = node
        .publish_local_hub_card(&app, &card, now)
        .await
        .unwrap_err();
    assert!(
        error.authority_refresh_required(),
        "words restore must refresh its recovery credentials"
    );
    assert!(host.script.lock().unwrap().puts.is_empty());
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
#[tokio::test]
async fn decrypted_rejected_framing_is_superseded_exactly_once() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let bad = install_stream(&host, &app, &node, None, &[255; 128]).await;
    assert_eq!(turn(&app, &node).await.published, 1);
    assert_ne!(
        host.current(&app, &node)
            .await
            .head
            .decode()
            .unwrap()
            .record_id,
        bad.record_id
    );
    for _ in 0..10 {
        assert_eq!(turn(&app, &node).await.authority_pages, 0);
    }
    assert_eq!(host.script.lock().unwrap().puts.len(), 1);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn local_page_read_error_during_open_never_becomes_a_rejected_snapshot() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let bad = install_stream(&host, &app, &node, None, &[255; 128]).await;
    let job = super::super::source::download_job(
        node.identity().account_id(),
        host.service.store_id(),
        &bad.record_id,
    );
    hub_store::mailbox::test_support::inject_staged_page_failure(
        node.identity().account_id(),
        job,
        0,
        1,
    );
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
    assert_eq!(turn(&app, &node).await.published, 1);
    assert_eq!(host.script.lock().unwrap().puts.len(), 1);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}

pub(super) fn stream(app: &HubApp, node: &LocalDeviceNode, unknown: bool, forged: bool) -> Vec<u8> {
    let now = hub_core::time::unix_now_ms_saturating();
    let card = node.prepare_local_hub_card(app, now).unwrap();
    let snapshot =
        materialize::fresh(app.store(), &node.shared_signing_device(), card.card()).unwrap();
    let mut start = snapshot.start().clone();
    if forged {
        start.signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    }
    let mut start = hub_core::codec::encode_canonical_body(&start).unwrap();
    if unknown {
        start.extend_from_slice(&[3, 3, 1, 7]);
    }
    let start = CanonicalBytes::<hub_core::mailbox::authority::AccountAuthorityStart, 328162>::from_bytes_preserving_unknown(start).unwrap();
    let mut bytes = Vec::new();
    hub_core::codec::write_canonical_child(&mut bytes, &start).unwrap();
    for page in snapshot.governance() {
        hub_core::codec::write_canonical_child(&mut bytes, page).unwrap();
    }
    bytes
}

mod content;
