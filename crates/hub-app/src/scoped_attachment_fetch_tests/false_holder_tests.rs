//! AS-7 row 24, TH-38 (`docs/design/protocol-guarantees.md`): an `ObjectHave`
//! hint is unsigned and can lie. A member announces a file it does not hold;
//! the fetcher asks the peers that announced a file first, so it asks the liar
//! first, is refused, and moves on to a real holder -- the author -- within the
//! bound one holder may take for one range. Real `LocalOnly` endpoints, real
//! permit exchange and the production Blob GET interceptor.

use super::*;

/// What one holder may take for one range before its place goes to the next
/// (`scoped_attachment_fetch::swarm::SWARM_RANGE_DEADLINE`).
const ONE_HOLDER_BOUND: Duration = Duration::from_secs(10);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_announcing_a_file_it_lacks_costs_the_fetch_at_most_one_holders_turn() {
    let author = with_timeout(spawn_real_iroh_owner(0xA8)).await;
    let liar = with_timeout(spawn_real_iroh_owner(0xA9)).await;
    let fetcher = with_timeout(spawn_real_iroh_member_with_fanout(
        "as7-th38-fetcher",
        accept_only_fanout(),
    ))
    .await;
    let liar_sessions = spawn_owner_scoped_runtime(&liar, accept_only_fanout());
    let base_ms = test_now_ms().saturating_sub(1_000);
    let room_id = author
        .app
        .scoped_rooms()
        .create_space(&author.device, "False hints", base_ms)
        .unwrap()
        .room_id;
    let channel_id = author
        .app
        .scoped_rooms()
        .create_channel(&author.device, room_id, "files", base_ms + 10)
        .unwrap();
    let liar_join = bootstrap_member_account(
        &author,
        &liar.app,
        &liar.device,
        liar.account_id,
        room_id,
        base_ms + 20,
    );
    liar.app.scoped_rooms().register_account_authority(
        fetcher
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    fetcher.app.scoped_rooms().register_account_authority(
        liar.app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let fetcher_join = bootstrap_mutual_membership(&author, &fetcher, room_id, base_ms + 100);
    for (account_id, membership_operation_id, now_ms) in [
        (
            liar.account_id,
            liar_join.unsigned.operation_id,
            base_ms + 200,
        ),
        (
            fetcher.account_id,
            fetcher_join.unsigned.operation_id,
            base_ms + 210,
        ),
    ] {
        author
            .app
            .scoped_rooms()
            .grant_channel_access(
                &author.device,
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id,
                    membership_operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                now_ms,
            )
            .unwrap();
    }
    author
        .app
        .scoped_rooms()
        .ensure_writer_lane(&author.device, room_id, channel_id, base_ms + 220)
        .unwrap();
    let source = tempfile::tempdir().unwrap();
    let bytes: Vec<_> = (0..7_000_u32).map(|index| (index % 239) as u8).collect();
    let sent = with_timeout(author.app.scoped_rooms().send_with_attachments(
        &author.device,
        &author.blobs,
        room_id,
        channel_id,
        "only the author holds this",
        vec![outgoing_attachment(
            source.path(),
            "held-by-author.bin",
            "application/octet-stream",
            &bytes,
        )],
        author.staging_dir.path(),
        base_ms + 230,
    ))
    .await
    .unwrap();
    let reference = message_attachment(
        &author.app,
        &author.device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .unwrap();

    let link = with_timeout(
        IrohScopedDialer::new(author.server.endpoint().clone())
            .dial(liar.server.endpoint().addr(), ALPN_ROOM_SCOPED_SESSION),
    )
    .await
    .unwrap();
    let session = with_timeout(scoped_session_initiate(
        &author.app,
        link.clone(),
        room_id,
        &author.device,
        test_now_ms(),
    ))
    .await
    .unwrap();
    let author_liar = with_timeout(establish_and_join_scoped_session(
        Arc::clone(&author.app),
        link,
        session,
        Arc::clone(&author.device),
        None,
        test_now_ms(),
    ))
    .await
    .unwrap();
    with_timeout(wait_for_connected_peer(
        &liar_sessions,
        room_id,
        author.account_id,
    ))
    .await;
    let author_fetcher =
        establish_real_scoped_session(&author, &fetcher, room_id, test_now_ms()).await;
    with_timeout(wait_for(|| {
        [&liar.app, &fetcher.app]
            .into_iter()
            .zip([&liar.device, &fetcher.device])
            .all(|(app, device)| {
                message_attachment(app, device, room_id, channel_id, sent.operation_id).is_some_and(
                    |reference| reference.state == ScopedAttachmentState::NotDownloaded,
                )
            })
    }))
    .await;
    let liar_fetcher = establish_real_scoped_session(&liar, &fetcher, room_id, test_now_ms()).await;

    // The lie: the liar announces the file without holding it.
    assert!(matches!(
        with_timeout(
            liar.blobs.prepare_space_blob_fetch(
                reference.ciphertext_blob_hash,
                reference.ciphertext_bytes
            )
        )
        .await
        .unwrap(),
        hub_net::SpaceBlobFetchPreparation::Remote(_)
    ));
    liar.app
        .scoped_rooms()
        .announce_attachment_held(room_id, channel_id, reference.content_id);
    with_timeout(wait_for(|| {
        fetcher
            .app
            .scoped_rooms()
            .announced_attachment_holders(room_id, reference.content_id)
            .contains(&liar.account_id)
    }))
    .await;

    let started = tokio::time::Instant::now();
    let fetched = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&fetcher.app),
        &fetcher.endpoint,
        &fetcher.blobs,
        &fetcher.sessions,
        &ScopedAttachmentFetchGuards::default(),
        &fetcher.device,
        room_id,
        channel_id,
        sent.operation_id,
        reference.origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(&reference)),
    ))
    .await
    .expect("the fetch moves on to the author");
    let elapsed = started.elapsed();
    assert_eq!(fetched.provider_account_id, Some(author.account_id));
    assert!(
        elapsed < ONE_HOLDER_BOUND,
        "the false hint cost at most one holder's turn: {elapsed:?}"
    );
    assert_eq!(
        message_attachment(
            &fetcher.app,
            &fetcher.device,
            room_id,
            channel_id,
            sent.operation_id
        )
        .unwrap()
        .state,
        ScopedAttachmentState::Available
    );

    for handle in [author_liar, author_fetcher, liar_fetcher] {
        let _ = handle.stop().await;
    }
    let _ = liar_sessions.shutdown().await;
    let _ = fetcher.sessions.shutdown().await;
    author.content_runtime.shutdown().await;
    with_timeout(author.server.shutdown()).await.unwrap();
    liar.content_runtime.shutdown().await;
    with_timeout(liar.server.shutdown()).await.unwrap();
    with_timeout(fetcher.endpoint.close()).await;
    with_timeout(author.mailbox_endpoint.close()).await;
    with_timeout(liar.mailbox_endpoint.close()).await;
}
