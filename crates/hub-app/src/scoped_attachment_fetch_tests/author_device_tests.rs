//! SW-4b: a file of an author with two devices lives only on the device that
//! uploaded it -- no device mirrors another's uploads. A member whose session
//! with that account landed on the other device must still get it: the
//! device it reached refuses (`NOT_CUSTODIED`), and the fetch then dials the
//! author's devices one by one, the uploader first, within the targeted dial
//! deadline.
//!
//! Real `LocalOnly` endpoints, real permit exchange and the production Blob
//! GET interceptor: the author's devices A (the uploader) and B share one
//! account seed and its governance; B learns the Space and the message over a
//! real sibling session with A, never the file.

use hub_core::room_scoped_session::RoomScopedAttachmentPermitRefusal;
use hub_crypto::{AccountMnemonic, OsEntropy};
use hub_net::SpaceBlobFetchPreparation;

use super::{sibling_avatar_tests::merge_sibling_governance, *};
use crate::scoped_room::ScopedAttachmentPermitRequestError;

/// The author's two devices, the member fetching from them, and the file.
struct AuthorDevices {
    author: AccountId,
    uploader_device_id: hub_core::ids::DeviceId,
    /// `None` once the uploader went offline.
    uploader: Option<(RealIrohOwner, ScopedRoomSessionRuntime)>,
    other: RealIrohOwner,
    other_sessions: ScopedRoomSessionRuntime,
    fetcher: RealIrohMember,
    sibling_handle: ScopedSyncHandle,
    other_handle: ScopedSyncHandle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    reference: ScopedMessageAttachmentReference,
}

async fn shut_down_device(device: RealIrohOwner, sessions: ScopedRoomSessionRuntime) {
    let _ = sessions.shutdown().await;
    device.content_runtime.shutdown().await;
    let _ = device.server.shutdown().await;
    with_timeout(device.mailbox_endpoint.close()).await;
}

impl AuthorDevices {
    async fn take_uploader_offline(&mut self) {
        let (uploader, sessions) = self.uploader.take().expect("the uploader is online");
        shut_down_device(uploader, sessions).await;
    }

    async fn shutdown(mut self) {
        let _ = self.sibling_handle.stop().await;
        let _ = self.other_handle.stop().await;
        if let Some((uploader, sessions)) = self.uploader.take() {
            shut_down_device(uploader, sessions).await;
        }
        shut_down_device(self.other, self.other_sessions).await;
        let _ = self.fetcher.sessions.shutdown().await;
        with_timeout(self.fetcher.endpoint.close()).await;
    }

    /// Whether the blob store `blobs` holds the file whole.
    async fn holds_file(&self, blobs: &FilesystemBlobStore) -> bool {
        matches!(
            with_timeout(blobs.prepare_space_blob_fetch(
                self.reference.ciphertext_blob_hash,
                self.reference.ciphertext_bytes,
            ))
            .await
            .unwrap(),
            SpaceBlobFetchPreparation::Local(_)
        )
    }

    async fn fetch(
        &self,
    ) -> Result<
        crate::scoped_attachment_fetch::ScopedAttachmentFetchOutcome,
        ScopedAttachmentFetchError,
    > {
        fetch_scoped_attachment_ciphertext(
            Arc::clone(&self.fetcher.app),
            &self.fetcher.endpoint,
            &self.fetcher.blobs,
            &self.fetcher.sessions,
            &ScopedAttachmentFetchGuards::default(),
            &self.fetcher.device,
            self.room_id,
            self.channel_id,
            self.create_operation_id,
            self.reference.origin_operation_id,
            &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(
                &self.reference,
            )),
        )
        .await
    }
}

/// The author's uploader A and other device B, both online, B holding the
/// message but not its file; the fetcher's one session with the author runs
/// with B. The fetcher has met A once before, so a dial to A's bare
/// endpoint id resolves (`LocalOnly` has no discovery; see the targeted dial
/// test in the parent module).
async fn author_devices(markers: (u8, u8), password: &str) -> AuthorDevices {
    let seed = AccountMnemonic::generate(&mut OsEntropy)
        .expect("generate a fresh account seed")
        .expose_words()
        .to_string();
    let uploader = with_timeout(spawn_real_iroh_owner_with_seed(markers.0, Some(&seed))).await;
    let other = with_timeout(spawn_real_iroh_owner_with_seed(markers.1, Some(&seed))).await;
    assert_eq!(uploader.account_id, other.account_id);
    assert_ne!(uploader.device.device_id(), other.device.device_id());
    merge_sibling_governance(&uploader.app, &other.app, uploader.account_id);
    merge_sibling_governance(&other.app, &uploader.app, uploader.account_id);
    let uploader_sessions = spawn_owner_scoped_runtime(&uploader, accept_only_fanout());
    let other_sessions = spawn_owner_scoped_runtime(&other, accept_only_fanout());
    let fetcher = with_timeout(spawn_real_iroh_member_with_fanout(
        password,
        accept_only_fanout(),
    ))
    .await;

    let base_ms = test_now_ms();
    let room_id = uploader
        .app
        .scoped_rooms()
        .create_space(&uploader.device, "SW-4b Space", base_ms)
        .unwrap()
        .room_id;
    let channel_id = uploader
        .app
        .scoped_rooms()
        .create_channel(&uploader.device, room_id, "general", base_ms + 10)
        .unwrap();
    uploader
        .app
        .scoped_rooms()
        .ensure_writer_lane(&uploader.device, room_id, channel_id, base_ms + 20)
        .unwrap();
    let fetcher_accept = bootstrap_mutual_membership(&uploader, &fetcher, room_id, base_ms);
    other.app.scoped_rooms().register_account_authority(
        fetcher
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    uploader
        .app
        .scoped_rooms()
        .grant_channel_access(
            &uploader.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: fetcher.account_id,
                membership_operation_id: fetcher_accept.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            base_ms + 260,
        )
        .unwrap();
    other
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            space_scope_operations_for_tests(uploader.app.store(), room_id).unwrap(),
            Vec::new(),
        )
        .expect("the other device holds the Space scope, the fetcher's membership included");

    let source_dir = tempfile::tempdir().unwrap();
    let source_bytes: Vec<u8> = (0..6_000_u32).map(|index| (index % 241) as u8).collect();
    let sent = with_timeout(uploader.app.scoped_rooms().send_with_attachments(
        &uploader.device,
        &uploader.blobs,
        room_id,
        channel_id,
        "only the uploading device keeps this",
        vec![outgoing_attachment(
            source_dir.path(),
            "uploaded-on-a.bin",
            "application/octet-stream",
            &source_bytes,
        )],
        uploader.staging_dir.path(),
        base_ms + 300,
    ))
    .await
    .expect("the uploader posts one file");
    let reference = message_attachment(
        &uploader.app,
        &uploader.device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .expect("the uploader resolves its own file");
    assert_eq!(reference.state, ScopedAttachmentState::Available);

    // The uploader's sibling session with B: B learns the channel and the
    // message, never the file.
    let link = with_timeout(
        IrohScopedDialer::new(uploader.server.endpoint().clone())
            .dial(other.server.endpoint().addr(), ALPN_ROOM_SCOPED_SESSION),
    )
    .await
    .expect("the uploader dials its sibling");
    let session = with_timeout(scoped_session_initiate(
        &uploader.app,
        link.clone(),
        room_id,
        &uploader.device,
        base_ms + 600,
    ))
    .await
    .expect("the sibling handshake passes");
    let sibling_handle = with_timeout(establish_and_join_scoped_session(
        Arc::clone(&uploader.app),
        link,
        session,
        Arc::clone(&uploader.device),
        None,
        base_ms + 600,
    ))
    .await
    .expect("the sibling sync session starts");
    with_timeout(wait_for(|| {
        message_attachment(
            &other.app,
            &other.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .is_some_and(|held| held.state == ScopedAttachmentState::NotDownloaded)
    }))
    .await;

    // The fetcher meets the uploader once, then that session ends: only the
    // path knowledge stays.
    let warm_up = establish_real_scoped_session(&uploader, &fetcher, room_id, base_ms + 800).await;
    let _ = warm_up.stop().await;
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    while fetcher
        .sessions
        .connected_peers(room_id)
        .await
        .contains(&uploader.account_id)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the warm-up session was never reaped"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // The fetcher's one session with the author account runs with B.
    let other_handle =
        establish_real_scoped_session(&other, &fetcher, room_id, base_ms + 1_000).await;
    with_timeout(wait_for(|| {
        message_attachment(
            &fetcher.app,
            &fetcher.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .is_some_and(|held| held.state == ScopedAttachmentState::NotDownloaded)
    }))
    .await;

    AuthorDevices {
        author: uploader.account_id,
        uploader_device_id: uploader.device.device_id(),
        uploader: Some((uploader, uploader_sessions)),
        other,
        other_sessions,
        fetcher,
        sibling_handle,
        other_handle,
        room_id,
        channel_id,
        create_operation_id: sent.operation_id,
        reference,
    }
}

/// The fetcher's session with the author landed on B, which never held the
/// file: B refuses, the fetch dials the uploader A by device, and A serves
/// it. B still does not hold the file afterward -- nothing mirrored it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_held_only_by_the_uploading_device_is_fetched_from_it_by_device() {
    let fixture = author_devices((0xA1, 0xA2), "sw4b-fetcher-reaches-uploader").await;
    let author = fixture.author;
    assert_eq!(
        fixture
            .fetcher
            .sessions
            .connected_peers(fixture.room_id)
            .await,
        vec![author],
        "the fetcher holds one session with the author, with the other device"
    );
    assert!(!fixture.holds_file(&fixture.other.blobs).await);

    let outcome = with_timeout(fixture.fetch())
        .await
        .expect("the fetch reaches the uploading device");
    assert_eq!(outcome.provider_account_id, Some(author));
    assert_eq!(outcome.content_id, fixture.reference.content_id);
    assert!(fixture.holds_file(&fixture.fetcher.blobs).await);
    assert_eq!(
        message_attachment(
            &fixture.fetcher.app,
            &fixture.fetcher.device,
            fixture.room_id,
            fixture.channel_id,
            fixture.create_operation_id,
        )
        .unwrap()
        .state,
        ScopedAttachmentState::Available
    );
    let providers = fixture
        .fetcher
        .sessions
        .connected_attachment_providers(fixture.room_id)
        .await;
    assert!(
        providers
            .iter()
            .any(|provider| provider.device_id() == fixture.uploader_device_id),
        "the fetcher dialed the uploading device itself"
    );
    assert!(
        !fixture.holds_file(&fixture.other.blobs).await,
        "the other device mirrors nothing"
    );
    fixture.shutdown().await;
}

/// No device of the author can hand the file over: B never held it and the
/// uploader A is offline. The fetch asks B, dials A once by device, and
/// fails within the targeted dial deadline with B's refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_no_reachable_author_device_holds_fails_within_the_deadline() {
    let mut fixture = author_devices((0xA3, 0xA4), "sw4b-fetcher-uploader-offline").await;
    fixture.take_uploader_offline().await;

    let started = tokio::time::Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(90), fixture.fetch())
        .await
        .expect("the fetch ends on its own");
    let elapsed = started.elapsed();
    assert!(
        matches!(
            result,
            Err(ScopedAttachmentFetchError::EveryPeerRefused(
                ScopedAttachmentPermitRequestError::Refused(
                    RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED
                )
            ))
        ),
        "the other device's refusal is the answer: {result:?}"
    );
    assert!(
        elapsed < crate::scoped_attachment_fetch::TARGETED_DIAL_DEADLINE + Duration::from_secs(10),
        "bounded by the targeted dial deadline: {elapsed:?}"
    );
    assert!(!fixture.holds_file(&fixture.fetcher.blobs).await);
    assert!(!fixture.holds_file(&fixture.other.blobs).await);
    fixture.shutdown().await;
}
