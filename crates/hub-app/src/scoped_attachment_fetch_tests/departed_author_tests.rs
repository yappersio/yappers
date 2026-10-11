//! A Space file stays available after its author leaves or is kicked, as
//! Discord keeps a departed member's attachments: the members that hold a
//! copy serve it by content id, whatever the author's membership, to any
//! member allowed to read the channel -- one that was there but never
//! opened it, and one that joined only after the author was gone (the
//! design's "an author posts an image and leaves, members spread it from
//! their reseed copies", internal notes).
//!
//! Real `LocalOnly` endpoints, real permit exchange and the production Blob
//! GET interceptor: the owner O opens the member A's file, A departs and goes
//! offline, then C (a member who never opened it) and D (who joins after
//! A's departure) each fetch it from O alone.

use hub_core::room_permissions::RoomHistoryEntitlement;

use super::*;

#[derive(Clone, Copy, Debug)]
enum Departure {
    Leave,
    Kick,
}

fn grant_read_write(
    owner: &RealIrohOwner,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
    membership_operation_id: RoomOperationId,
    now_ms: u64,
) {
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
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

/// Retries `attempt` (one that commits nothing before it succeeds) until it
/// does, bounded like [`wait_for`].
async fn until_ok<T, E: std::fmt::Debug>(mut attempt: impl FnMut() -> Result<T, E>) -> T {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        match attempt() {
            Ok(value) => return value,
            Err(error) => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "never succeeded within {WAIT_FOR_HARD_BOUND:?}: {error:?}"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }
}

async fn wait_not_downloaded(
    member: &RealIrohMember,
    room_id: RoomId,
    channel_id: RoomChannelId,
    message: RoomOperationId,
) -> ScopedMessageAttachmentReference {
    // Bounded by `wait_for` alone: after a kick the channel's key epoch
    // rotates, and a member joining later waits for the older epoch's key
    // before the message opens (8 to 30 s and more here).
    wait_for(|| {
        message_attachment(&member.app, &member.device, room_id, channel_id, message)
            .is_some_and(|reference| reference.state == ScopedAttachmentState::NotDownloaded)
    })
    .await;
    message_attachment(&member.app, &member.device, room_id, channel_id, message).unwrap()
}

#[allow(clippy::too_many_arguments)]
async fn fetch_from_holder_and_export(
    member: &RealIrohMember,
    holder: AccountId,
    room_id: RoomId,
    channel_id: RoomChannelId,
    message: RoomOperationId,
    reference: &ScopedMessageAttachmentReference,
    bytes: &[u8],
) {
    let fetched = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&member.app),
        &member.endpoint,
        &member.blobs,
        &member.sessions,
        &ScopedAttachmentFetchGuards::default(),
        &member.device,
        room_id,
        channel_id,
        message,
        reference.origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(reference)),
    ))
    .await
    .expect("a member fetches the departed author's file from a holder");
    assert_eq!(fetched.provider_account_id, Some(holder));
    let export = tempfile::tempdir().unwrap();
    let destination = export.path().join("departed.bin");
    with_timeout(member.app.scoped_rooms().export_scoped_attachment(
        &member.device,
        &member.blobs,
        room_id,
        channel_id,
        reference.origin_operation_id,
        &destination,
    ))
    .await
    .unwrap();
    assert_eq!(std::fs::read(destination).unwrap(), bytes);
}

async fn holders_keep_serving_after_the_author_departs(departure: Departure, marker: u8) {
    let owner = with_timeout(spawn_real_iroh_owner(marker)).await;
    let author = with_timeout(spawn_real_iroh_owner(marker + 1)).await;
    let early = with_timeout(spawn_real_iroh_member_with_fanout(
        "departed-early",
        accept_only_fanout(),
    ))
    .await;
    let late = with_timeout(spawn_real_iroh_member_with_fanout(
        "departed-late",
        accept_only_fanout(),
    ))
    .await;
    let owner_sessions = spawn_owner_scoped_runtime(&owner, accept_only_fanout());
    // Authored times precede wall time: serving leases use real time.
    let base_ms = test_now_ms().saturating_sub(20_000);
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Departed", base_ms)
        .unwrap()
        .room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "files", base_ms + 10)
        .unwrap();
    // Members who join later read the channel's whole retained history.
    owner
        .app
        .scoped_rooms()
        .set_history_policy(
            &owner.device,
            room_id,
            RoomHistoryEntitlement::ALL_RETAINED,
            base_ms + 15,
        )
        .unwrap();
    let author_join = bootstrap_member_account(
        &owner,
        &author.app,
        &author.device,
        author.account_id,
        room_id,
        base_ms + 20,
    );
    // Every member validates the author's operations.
    for member in [&early, &late] {
        member.app.scoped_rooms().register_account_authority(
            author
                .app
                .scoped_rooms()
                .local_account_authority(room_id)
                .unwrap(),
        );
    }
    let early_join = bootstrap_mutual_membership(&owner, &early, room_id, base_ms + 100);
    grant_read_write(
        &owner,
        room_id,
        channel_id,
        author.account_id,
        author_join.unsigned.operation_id,
        base_ms + 200,
    );
    grant_read_write(
        &owner,
        room_id,
        channel_id,
        early.account_id,
        early_join.unsigned.operation_id,
        base_ms + 210,
    );
    let current = owner.app.store().content_resource_policy().get().unwrap();
    let mut policy = current.policy;
    policy.enabled = true;
    policy.paused = false;
    crate::replace_content_resource_policy(&owner.app, current.revision, policy).unwrap();

    // The author syncs with the owner, then posts a file.
    let link = with_timeout(
        IrohScopedDialer::new(author.server.endpoint().clone())
            .dial(owner.server.endpoint().addr(), ALPN_ROOM_SCOPED_SESSION),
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
    let author_owner = with_timeout(establish_and_join_scoped_session(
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
        &owner_sessions,
        room_id,
        author.account_id,
    ))
    .await;
    with_timeout(until_ok(|| {
        author.app.scoped_rooms().ensure_writer_lane(
            &author.device,
            room_id,
            channel_id,
            test_now_ms(),
        )
    }))
    .await;
    let source = tempfile::tempdir().unwrap();
    let bytes: Vec<_> = (0..12_000_u32).map(|index| (index % 239) as u8).collect();
    let sent = with_timeout(author.app.scoped_rooms().send_with_attachments(
        &author.device,
        &author.blobs,
        room_id,
        channel_id,
        "my file, before I go",
        vec![outgoing_attachment(
            source.path(),
            "departed.bin",
            "application/octet-stream",
            &bytes,
        )],
        author.staging_dir.path(),
        test_now_ms(),
    ))
    .await
    .unwrap();

    // The owner opens it, from the author.
    with_timeout(wait_for(|| {
        message_attachment(
            &owner.app,
            &owner.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .is_some_and(|reference| reference.state == ScopedAttachmentState::NotDownloaded)
    }))
    .await;
    let reference = message_attachment(
        &owner.app,
        &owner.device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .unwrap();
    let opened = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&owner.app),
        owner.server.endpoint(),
        &owner.blobs,
        &owner_sessions,
        &ScopedAttachmentFetchGuards::default(),
        &owner.device,
        room_id,
        channel_id,
        sent.operation_id,
        reference.origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(&reference)),
    ))
    .await
    .expect("the owner opens the author's file");
    assert_eq!(opened.provider_account_id, Some(author.account_id));

    // The author leaves or is kicked, then goes offline for good.
    match departure {
        Departure::Leave => {
            author
                .app
                .scoped_rooms()
                .leave_space(&author.device, room_id, test_now_ms())
                .unwrap();
        }
        Departure::Kick => {
            owner
                .app
                .scoped_rooms()
                .kick_member(&owner.device, room_id, author.account_id, test_now_ms())
                .unwrap();
        }
    }
    with_timeout(wait_for(|| {
        owner
            .app
            .scoped_rooms()
            .space_members(room_id)
            .is_ok_and(|members| {
                !members
                    .iter()
                    .any(|member| member.account_id == author.account_id)
            })
    }))
    .await;
    let _ = author_owner.stop().await;
    author.content_runtime.shutdown().await;
    let author_endpoint = author.server.endpoint().clone();
    with_timeout(author.server.shutdown()).await.unwrap();
    with_timeout(author_endpoint.close()).await;

    // A member that was there, but never opened the file, fetches it from
    // the owner's copy.
    let owner_early = establish_real_scoped_session(&owner, &early, room_id, test_now_ms()).await;
    let early_reference = wait_not_downloaded(&early, room_id, channel_id, sent.operation_id).await;
    fetch_from_holder_and_export(
        &early,
        owner.account_id,
        room_id,
        channel_id,
        sent.operation_id,
        &early_reference,
        &bytes,
    )
    .await;

    // So does a member that joins only after the author is gone.
    late.app.scoped_rooms().register_account_authority(
        early
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let late_base = test_now_ms();
    let late_join = bootstrap_mutual_membership(&owner, &late, room_id, late_base);
    grant_read_write(
        &owner,
        room_id,
        channel_id,
        late.account_id,
        late_join.unsigned.operation_id,
        late_base + 100,
    );
    let owner_late = establish_real_scoped_session(&owner, &late, room_id, test_now_ms()).await;
    let late_reference = wait_not_downloaded(&late, room_id, channel_id, sent.operation_id).await;
    fetch_from_holder_and_export(
        &late,
        owner.account_id,
        room_id,
        channel_id,
        sent.operation_id,
        &late_reference,
        &bytes,
    )
    .await;

    let _ = owner_early.stop().await;
    let _ = owner_late.stop().await;
    let _ = owner_sessions.shutdown().await;
    let _ = early.sessions.shutdown().await;
    let _ = late.sessions.shutdown().await;
    owner.content_runtime.shutdown().await;
    with_timeout(owner.server.shutdown()).await.unwrap();
    with_timeout(early.endpoint.close()).await;
    with_timeout(late.endpoint.close()).await;
    with_timeout(owner.mailbox_endpoint.close()).await;
    with_timeout(author.mailbox_endpoint.close()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_space_file_stays_fetchable_from_a_holder_after_its_author_leaves() {
    holders_keep_serving_after_the_author_departs(Departure::Leave, 0xE1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_space_file_stays_fetchable_from_a_holder_after_its_author_is_kicked() {
    holders_keep_serving_after_the_author_departs(Departure::Kick, 0xE3).await;
}
