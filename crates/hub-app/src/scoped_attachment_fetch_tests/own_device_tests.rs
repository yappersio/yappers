//! SW-4b for the local account's own file: a device keeps one session with a
//! sibling per Space, so the device that uploaded a file may be no sibling it
//! is connected to. Three devices of one account: A uploads, C holds its one
//! sibling session with B, which never held the file. C's fetch is refused by
//! B (`NOT_CUSTODIED`), then dials A by device and fetches from it.
//!
//! Real `LocalOnly` endpoints, real permit exchange and the production Blob
//! GET interceptor. C dials through [`GatedDialer`]: `LocalOnly` has no
//! discovery, so C's dials to A use A's in-process address, and they are
//! refused until the fetch starts, so C's own sibling ring cannot reach A
//! first and the fetch alone dials it.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use hub_crypto::{AccountMnemonic, OsEntropy};
use hub_net::{IrohEndpointAddr, ScopedLink, ScopedLinkError, ScopedLinkFuture};

use super::{sibling_avatar_tests::merge_sibling_governance, *};

/// Dials as [`IrohScopedDialer`] does, but a dial to `gated` is refused
/// until [`Self::open`], then goes to its in-process address.
struct GatedDialer {
    inner: IrohScopedDialer,
    gated: IrohEndpointAddr,
    open: AtomicBool,
    refused: AtomicUsize,
}

impl GatedDialer {
    fn open(&self) {
        self.open.store(true, Ordering::SeqCst);
    }

    fn refused(&self) -> usize {
        self.refused.load(Ordering::SeqCst)
    }
}

impl ScopedDialer for GatedDialer {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        Box::pin(async move {
            if remote.id != self.gated.id {
                return self.inner.dial(remote, alpn).await;
            }
            if !self.open.load(Ordering::SeqCst) {
                self.refused.fetch_add(1, Ordering::SeqCst);
                return Err(ScopedLinkError::Unreachable);
            }
            self.inner.dial(self.gated.clone(), alpn).await
        })
    }
}

/// [`spawn_real_iroh_member_with_seed`] for a device of the account `seed`,
/// whose runtime dials through a [`GatedDialer`] gating `gated`.
async fn spawn_gated_sibling(
    password: &str,
    seed: &str,
    gated: IrohEndpointAddr,
) -> (RealIrohMember, Arc<GatedDialer>) {
    let dir = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    let vault_password = VaultPassword::new(password);
    app.create_seeded_account_fixture(seed, InitialVaultProtector::Password(&vault_password))
        .unwrap();
    let unlocked = app
        .unlock_local_device_password(&vault_password, 1)
        .unwrap();
    let node = with_timeout(unlocked.bind(EndpointMode::LocalOnly))
        .await
        .expect("bind the sibling's real endpoint");
    let (identity, device, endpoint) = node.into_runtime_parts();
    let account_id = identity.account_id();
    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let dialer = Arc::new(GatedDialer {
        inner: IrohScopedDialer::new(endpoint.clone()),
        gated,
        open: AtomicBool::new(false),
        refused: AtomicUsize::new(0),
    });
    let listener = Arc::new(IrohScopedListener::bind(
        endpoint.clone(),
        ALPN_ROOM_SCOPED_SESSION,
    )) as Arc<dyn ScopedListener>;
    let sessions = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&app),
        identity,
        Arc::clone(&device),
        Arc::clone(&dialer) as Arc<dyn ScopedDialer>,
        listener,
        accept_only_fanout(),
    );
    (
        RealIrohMember {
            _dir: dir,
            _blobs_dir: blobs_dir,
            app,
            device,
            account_id,
            endpoint,
            blobs,
            sessions,
        },
        dialer,
    )
}

/// Dials `target`'s scoped endpoint from `from` and runs the sibling
/// handshake and sync there; `target`'s own runtime accepts it.
async fn sibling_session(
    from: &RealIrohOwner,
    target: IrohEndpointAddr,
    room_id: RoomId,
    now_ms: u64,
) -> ScopedSyncHandle {
    let link = with_timeout(
        IrohScopedDialer::new(from.server.endpoint().clone())
            .dial(target, ALPN_ROOM_SCOPED_SESSION),
    )
    .await
    .expect("a device dials its sibling");
    let session = with_timeout(scoped_session_initiate(
        &from.app,
        link.clone(),
        room_id,
        &from.device,
        now_ms,
    ))
    .await
    .expect("the sibling handshake passes");
    with_timeout(establish_and_join_scoped_session(
        Arc::clone(&from.app),
        link,
        session,
        Arc::clone(&from.device),
        None,
        now_ms,
    ))
    .await
    .expect("the sibling sync session starts")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_own_file_held_only_by_the_uploading_sibling_is_fetched_from_it_by_device() {
    let seed = AccountMnemonic::generate(&mut OsEntropy)
        .expect("generate a fresh account seed")
        .expose_words()
        .to_string();
    let uploader = with_timeout(spawn_real_iroh_owner_with_seed(0xA6, Some(&seed))).await;
    let other = with_timeout(spawn_real_iroh_owner_with_seed(0xA7, Some(&seed))).await;
    let (fetcher, gate) =
        spawn_gated_sibling("sw4b-own-fetcher", &seed, uploader.server.endpoint().addr()).await;
    let account_id = uploader.account_id;
    assert_eq!(other.account_id, account_id);
    assert_eq!(fetcher.account_id, account_id);
    merge_sibling_governance(&uploader.app, &other.app, account_id);
    merge_sibling_governance(&uploader.app, &fetcher.app, account_id);
    merge_sibling_governance(&other.app, &uploader.app, account_id);
    merge_sibling_governance(&fetcher.app, &uploader.app, account_id);
    let uploader_sessions = spawn_owner_scoped_runtime(&uploader, accept_only_fanout());

    let base_ms = test_now_ms();
    let room_id = uploader
        .app
        .scoped_rooms()
        .create_space(&uploader.device, "SW-4b own Space", base_ms)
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
    let space_scope = space_scope_operations_for_tests(uploader.app.store(), room_id).unwrap();
    for app in [&other.app, &fetcher.app] {
        app.scoped_rooms()
            .import_operations(room_id, space_scope.clone(), Vec::new())
            .expect("each sibling holds the Space scope");
    }
    let source_dir = tempfile::tempdir().unwrap();
    let source_bytes: Vec<u8> = (0..7_000_u32).map(|index| (index % 233) as u8).collect();
    let sent = with_timeout(uploader.app.scoped_rooms().send_with_attachments(
        &uploader.device,
        &uploader.blobs,
        room_id,
        channel_id,
        "uploaded on A only",
        vec![outgoing_attachment(
            source_dir.path(),
            "own.bin",
            "application/octet-stream",
            &source_bytes,
        )],
        uploader.staging_dir.path(),
        base_ms + 30,
    ))
    .await
    .expect("A posts one file");
    let reference = message_attachment(
        &uploader.app,
        &uploader.device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .expect("A resolves its own file");

    // B learns the message from A, then serves C as C's one sibling.
    let other_uploader = sibling_session(
        &other,
        uploader.server.endpoint().addr(),
        room_id,
        base_ms + 600,
    )
    .await;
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
    let other_fetcher =
        sibling_session(&other, fetcher.endpoint.addr(), room_id, base_ms + 800).await;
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
    // C's own sibling ring tried A and was refused: joined to B, it does not
    // dial A again on its own.
    with_timeout(wait_for(|| gate.refused() > 0)).await;
    assert_eq!(
        fetcher.sessions.sibling_peers(room_id).await,
        vec![other.device.device_id()],
        "C's one sibling session runs with B"
    );
    gate.open();

    let outcome = with_timeout(fetch_scoped_attachment_ciphertext(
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
    .expect("C fetches its account's file from the uploading device");
    assert_eq!(outcome.provider_account_id, Some(account_id));
    assert_eq!(outcome.content_id, reference.content_id);
    assert_eq!(
        message_attachment(
            &fetcher.app,
            &fetcher.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .unwrap()
        .state,
        ScopedAttachmentState::Available
    );
    assert!(
        fetcher
            .sessions
            .sibling_peers(room_id)
            .await
            .contains(&uploader.device.device_id()),
        "C dialed the uploading device itself"
    );
    assert_eq!(
        message_attachment(
            &other.app,
            &other.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .unwrap()
        .state,
        ScopedAttachmentState::NotDownloaded,
        "B mirrors nothing"
    );

    let _ = other_uploader.stop().await;
    let _ = other_fetcher.stop().await;
    let _ = uploader_sessions.shutdown().await;
    let _ = fetcher.sessions.shutdown().await;
    uploader.content_runtime.shutdown().await;
    let _ = uploader.server.shutdown().await;
    other.content_runtime.shutdown().await;
    let _ = other.server.shutdown().await;
    with_timeout(fetcher.endpoint.close()).await;
    with_timeout(uploader.mailbox_endpoint.close()).await;
    with_timeout(other.mailbox_endpoint.close()).await;
}
