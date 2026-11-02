//! Server abandonment resets page progress while keeping the exact app candidate identity and bytes.
use super::scripted::Host;
use super::*;
#[tokio::test]
async fn twenty_four_hour_abandonment_retries_the_same_reseal_from_page_zero() {
    let host = Host::new().await;
    let (_directory, app, node) = host.account().await;
    let account = node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(ACCOUNT_PASSWORD),
            now,
        )
        .unwrap();
    super::access::rotate(&app, &root);
    let device = node.shared_signing_device();
    let card = node.prepare_local_hub_card(&app, now).unwrap();
    let target = materialize::targets(app.store(), &device, card.card(), now)
        .unwrap()
        .remove(0);
    let previous = host.current(&app, &node).await.head.decode().unwrap();
    let snapshot =
        crate::mailbox::authority::frozen::read(app.store(), target.existing.as_ref().unwrap())
            .unwrap();
    let mut plain = Vec::new();
    hub_core::mailbox::record_stream::write_authority_stream(
        snapshot.start(),
        snapshot.governance(),
        &mut plain,
    )
    .unwrap();
    let mut head = previous.clone();
    OsEntropy.fill(&mut head.record_id).unwrap();
    head.expected_current = Some(previous.record_id);
    head.revision += 1;
    head.page_count = 2;
    let mut pages = Vec::new();
    for (index, chunk) in plain.chunks(plain.len().div_ceil(2)).enumerate() {
        pages.push(
            hub_crypto::mailbox::seal_authority_page(
                &target.seal_key,
                &hub_crypto::mailbox::RecordPageContext {
                    store: target.service,
                    record_id: &head.record_id,
                    index: index as u32,
                    count: 2,
                    plaintext_hash: &head.plaintext_hash,
                },
                chunk,
                &mut OsEntropy,
            )
            .unwrap(),
        );
    }
    assert_eq!(pages.len(), 2);
    head.total_bytes = pages.iter().map(|page| page.len() as u32).sum();
    head.digest = hub_crypto::mailbox::record_digest(pages.iter().map(Vec::as_slice)).unwrap();
    let head = target
        .slot
        .sign_record_head(target.service, target.allocation, head)
        .unwrap();
    let candidate = app
        .store()
        .mailbox()
        .persist_authority_candidate(
            hub_store::mailbox::restore::PublicationInput {
                ownership: &target.ownership,
                account,
                store: target.service,
                job: [239; 16],
                head: CanonicalBytes::from_value(&head).unwrap(),
                recovery_seed: None,
                pages: &pages,
                retire_previous_day: target.retire_previous_day,
                now_ms: now,
            },
            snapshot.authority(),
            snapshot.start().revision,
            false,
            target.existing.as_ref(),
            target.seal_key,
        )
        .unwrap();
    let resources = app.mailbox_resources.get(account).unwrap();
    let connections = AccountMailboxConnections::with_account_resources(
        account,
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
    let first = app
        .store()
        .mailbox()
        .publication_page(&candidate, 0)
        .unwrap();
    assert!(
        !connection
            .publish_record(&mut opportunity, [240; 16], &first)
            .await
            .unwrap()
            .complete
    );
    app.store()
        .mailbox()
        .record_publication_result(&candidate, 0, false)
        .unwrap();
    host.offset
        .store(86_400_001, std::sync::atomic::Ordering::Relaxed);
    let expired = host.store.cleanup_records((host.clock)().unwrap()).unwrap();
    assert!(*expired.outcome() > 0);
    let last = app
        .store()
        .mailbox()
        .publication_page(&candidate, 1)
        .unwrap();
    assert!(
        !connection
            .publish_record(&mut opportunity, [241; 16], &last)
            .await
            .unwrap()
            .complete
    );
    app.store()
        .mailbox()
        .record_publication_result(&candidate, 1, false)
        .unwrap();
    let resumed = app
        .store()
        .mailbox()
        .durable_publication(account, candidate.job())
        .unwrap()
        .unwrap();
    assert_eq!(resumed.next_page(), 0);
    assert!(
        hub_core::codec::encode_canonical_body(
            &app.store().mailbox().publication_page(&resumed, 0).unwrap()
        )
        .unwrap()
            == hub_core::codec::encode_canonical_body(&first).unwrap()
    );
    assert!(
        super::super::upload::turn(
            &app.shared_store(),
            &resources,
            &mut opportunity,
            &connection,
            resumed
        )
        .await
        .unwrap()
        .0
    );
    assert_eq!(
        connection
            .owned_record(
                &mut opportunity,
                hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
                Some(head.record_id),
                0
            )
            .await
            .unwrap()
            .head
            .decode()
            .unwrap()
            .record_id,
        head.record_id
    );
    drop(opportunity);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
