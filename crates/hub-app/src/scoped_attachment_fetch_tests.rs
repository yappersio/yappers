//! ADR 0055 plan slice S23c2b end-to-end proof, in the spirit of
//! `crate::scoped_room::real_iroh_tests` (S14): a real transfer over real
//! Iroh (`EndpointMode::LocalOnly`), on a multi-threaded runtime, with every
//! wait bounded -- see that module's own doc for why (real endpoints need
//! real time; a bare endpoint id is unresolvable in `LocalOnly` from a cold
//! start; `ScopedRoomSessionRuntime`'s own inbound admission reads the real
//! clock directly). Gated `#[cfg(all(test, windows))]` at this file's own
//! `mod` declaration in `lib.rs`, matching every other real-iroh test in
//! this crate, all of which are windows-only.
//!
//! ## Two different transports for two different roles
//!
//! The **owner** (the attachment's provider) runs a real
//! [`AccountProtocolServer`] with content configured
//! (`start_with_mailbox_route_and_content`), so [`crate::content_serve`]'s
//! own serve interception -- the scoped-attachment permit-consuming Blob
//! GET branch -- is genuinely exercised, not stubbed. The **member** (the
//! fetcher) never serves anything in this test, so it needs no content
//! server of its own; it runs a raw bound endpoint driving its own real
//! [`crate::scoped_room::ScopedRoomSessionRuntime`] directly -- the exact
//! layer [`crate::AccountNetworkRuntime::fetch_scoped_attachment`] depends
//! on in production, reached here without paying for every other
//! background runtime `AccountNetworkRuntime` also owns (mailbox polling,
//! delivery retry, route publication, ...), none of which this slice's own
//! fetch use case touches. [`crate::scoped_attachment_fetch::fetch_scoped_attachment_ciphertext`]
//! -- the free function that method forwards to -- is called directly for
//! exactly that reason.
//!
//! ## Why the owner dials the member, not the other way around
//!
//! Neither side's own reconciliation loop can perform the *first* dial to
//! a bare endpoint id in `EndpointMode::LocalOnly` -- that mode binds no
//! discovery service at all, per `real_iroh_tests`'s own module doc, and
//! `ScopedRoomSessionRuntime`'s outbound attempt always dials a bare id
//! (`endpoint_addr_from_device_route(endpoint_id, None)`). This test
//! sidesteps that the same way `real_iroh_tests` does: it drives one side's
//! dial manually, with an address it already holds directly (the member's
//! own `endpoint.addr()`, obtained in-process, never resolved over the
//! network) -- here, the owner, driven through `scoped_session_initiate`/
//! `establish_and_join_scoped_session` exactly as `real_iroh_tests` drives
//! both of its own sides. The member's side of the *same* link is picked
//! up entirely by its own `ScopedRoomSessionRuntime`'s ordinary inbound
//! accept loop -- no bypass, no second code path, just the production
//! runtime doing what it already does for a real inbound link.
//!
//! Membership itself is bootstrapped locally (register mutual authorities,
//! invite, request/accept join, import the acceptance) rather than over the
//! network -- `account_protocol_server::sibling_protocol_tests`'s own
//! `scoped_alpn_accepts_a_local_only_session` shape. This test's own focus
//! is the attachment transfer; ADR 0055 plan slice S14's real-iroh test
//! already proves the S11b2 join exchange end to end, and re-driving it here
//! would prove nothing new while adding real network time to every run.
//! Once both sides already show mutual membership, `establish_and_join_scoped_session`
//! classifies both peers as `Member` and starts the ordinary sync loop
//! directly -- the exact real anti-entropy pass that then delivers the
//! channel, its writer lane, the channel epoch key grant and the message to
//! the member, proving genuine sync (not a manual import) is what leaves it
//! in [`ScopedAttachmentState::NotDownloaded`] for its one attachment.
//!
//! ## What this test proves, and what it does not
//!
//! Proves: an owner posts a message with a real attachment; a member with
//! channel access, having received that message over a real sync session,
//! fetches the attachment through [`fetch_scoped_attachment_ciphertext`]
//! from the owner over a real Blob GET; the member's own projection flips to
//! `Available`; exporting it on the member's device reproduces the owner's
//! exact source bytes. Then, delete-wins end to end: once the owner deletes
//! the message (synced to the member over the same still-live session), a
//! second fetch attempt for the identical reference -- on this same member,
//! which already holds the bytes -- is refused with
//! [`crate::ScopedAttachmentFetchError::MessageDeleted`], never treated as
//! "already available".
//!
//! Does not prove: `AccountNetworkRuntime::fetch_scoped_attachment` itself
//! (a five-line forwarder resolving `self.content_blobs()`/`self.signing_device()`
//! before calling the exact same free function this test calls directly --
//! see this module's own "Two different transports" section for why); more
//! than one connected peer, or a peer that refuses a permit (S23c2a's own
//! sync-loop tests already cover the permit exchange's own refusal/timeout
//! paths in memory); or GC actually reclaiming a deleted attachment's now-
//! unreferenced blob (a known, separately-tracked gap, same as the
//! authoring side's own equivalent leak).

use std::{sync::Arc, time::Duration};

use hub_core::{
    ALPN_ROOM_SCOPED_SESSION,
    content::ContentFileName,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    wire::ContentType,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointConfig, EndpointMode, FilesystemBlobStore, IrohScopedDialer, IrohScopedListener,
    ScopedDialer, ScopedListener,
};
use iroh::SecretKey;

use crate::{
    AccountContentRuntimeConfig, AccountProtocolServer, ContentResourceCondition,
    ContentResourceSignals, DefaultMailboxRoute, HubApp, InitialVaultProtector,
    ScopedAttachmentFetchError, ScopedAttachmentState, ScopedMessageAttachmentReference,
    ScopedMessageContent, ScopedMessagePageRequest, ScopedOutgoingAttachment,
    ScopedSessionVisibility, establish_and_join_scoped_session,
    scoped_attachment_fetch::{ScopedAttachmentFetchGuards, fetch_scoped_attachment_ciphertext},
    scoped_room::{ScopedRoomSessionRuntime, test_support::space_scope_operations_for_tests},
    scoped_session_initiate,
};

/// Bound on every discrete, finite network operation this test awaits.
/// Copied in spirit from `real_iroh_tests::OPERATION_TIMEOUT`.
const OPERATION_TIMEOUT: Duration = Duration::from_secs(30);

/// Hard ceiling (real time) on this file's own polling waits.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(90);

/// Real wall-clock milliseconds. Copied from `real_iroh_tests::test_now_ms`;
/// see this module's own doc, and that file's, for why every `now_ms` this
/// test authors against is derived from this rather than a small standalone
/// constant.
fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// Bounds one `.await` so a regression fails this test promptly instead of
/// hanging until the coordinator's own kill bound. Copied in spirit from
/// `real_iroh_tests::with_timeout`.
async fn with_timeout<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(OPERATION_TIMEOUT, future)
        .await
        .expect("operation must not hang past the test's timeout bound")
}

/// Polls `condition` every 20 real milliseconds until it becomes true,
/// bounded by [`WAIT_FOR_HARD_BOUND`] of real time. Copied in spirit from
/// `real_iroh_tests::wait_for` (this test runs no paused clock either).
async fn wait_for(mut condition: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if condition() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition never became true within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Polls until the member's own `ScopedRoomSessionRuntime` reports a live
/// session with `expected` in `room_id` -- `connected_peers` is itself
/// `async`, so this cannot reuse the plain synchronous [`wait_for`] above.
async fn wait_for_connected_peer(
    sessions: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    expected: AccountId,
) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if sessions.connected_peers(room_id).await.contains(&expected) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "peer never connected within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Binds a throwaway `LocalOnly` endpoint purely to derive a
/// [`DefaultMailboxRoute`] from its own address -- this test never actually
/// exercises mailbox delivery, matching `account_network_runtime::publication_tests`'s
/// own `mailbox` helper.
async fn mailbox_route(marker: u8) -> (hub_net::IrohEndpoint, DefaultMailboxRoute) {
    let endpoint = EndpointConfig::new(
        SecretKey::from_bytes(&[marker; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .expect("bind throwaway mailbox endpoint");
    let route = DefaultMailboxRoute::from_endpoint_addr(endpoint.addr())
        .expect("build a mailbox route from the throwaway endpoint's own address");
    (endpoint, route)
}

fn write_source_file(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write test source file");
    path
}

/// Copied from `scoped_room::attachment_tests`'s own identically-named
/// helper.
fn outgoing_attachment(
    dir: &std::path::Path,
    name: &str,
    media_type: &str,
    bytes: &[u8],
) -> ScopedOutgoingAttachment {
    ScopedOutgoingAttachment {
        source_path: write_source_file(dir, name, bytes),
        file_name: ContentFileName::new(name.to_owned()).unwrap(),
        media_type: ContentType::new(media_type.to_owned()).unwrap(),
    }
}

/// `create_operation_id`'s current first attachment reference, as `app`'s
/// own account currently resolves it -- `None` if the message itself is not
/// yet known, not yet resolvable, or carries no attachments at all.
/// `app: &Arc<HubApp>`, not `&HubApp`: `HubApp::scoped_rooms` itself
/// requires `self: &Arc<Self>`.
fn message_attachment(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> Option<ScopedMessageAttachmentReference> {
    let page = app
        .scoped_rooms()
        .messages(
            device,
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .ok()?;
    let view = page
        .messages
        .iter()
        .find(|view| view.create_operation_id == create_operation_id)?;
    let ScopedMessageContent::Available { attachments, .. } = &view.content else {
        return None;
    };
    attachments.first().cloned()
}

/// Whether `app`'s own account currently resolves `create_operation_id` as
/// deleted.
fn message_is_deleted(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> bool {
    let Ok(page) = app.scoped_rooms().messages(
        device,
        room_id,
        channel_id,
        ScopedMessagePageRequest {
            before: None,
            limit: 10,
        },
    ) else {
        return false;
    };
    page.messages.iter().any(|view| {
        view.create_operation_id == create_operation_id
            && matches!(&view.content, ScopedMessageContent::Deleted)
    })
}

/// ADR 0055 plan slice S23c2b. See this module's own doc for the full shape
/// and exactly what this does and does not cover. This whole file is
/// already gated `#[cfg(all(test, windows))]` at its own `mod` declaration
/// in `lib.rs` (matching `account_network_runtime::publication_tests`'s own
/// gate for the identical reason: everything in this file exists only for
/// this one real-network test), so no further per-item `#[cfg(windows)]` is
/// needed here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn member_fetches_owner_attachment_over_real_iroh_then_delete_wins() {
    let base_ms = test_now_ms();

    // ---- Owner: a real account-identity endpoint, router and
    // content-serve interception, so the provider half of this transfer is
    // genuinely exercised end to end.
    let owner_dir = tempfile::tempdir().unwrap();
    let owner_app = Arc::new(HubApp::open(Some(owner_dir.path())).unwrap());
    owner_app
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let (owner_mailbox_endpoint, owner_mailbox_route) = with_timeout(mailbox_route(0xC3)).await;
    let allowed_signals = ContentResourceSignals {
        network: ContentResourceCondition::Allowed,
        battery: ContentResourceCondition::Allowed,
    };
    let (_owner_signals, owner_signals_rx) = tokio::sync::watch::channel(allowed_signals);
    let owner_blobs_dir = tempfile::tempdir().unwrap();
    let owner_blobs = FilesystemBlobStore::load(owner_blobs_dir.path())
        .await
        .unwrap();
    let owner_content = AccountContentRuntimeConfig::new(owner_blobs.clone(), owner_signals_rx);
    let (owner_server, owner_content_runtime) =
        with_timeout(AccountProtocolServer::start_with_mailbox_route_and_content(
            Arc::clone(&owner_app),
            EndpointMode::LocalOnly,
            &owner_mailbox_route,
            &owner_content,
        ))
        .await
        .expect("start the owner's real account protocol server with content");
    let owner_device = owner_server.shared_signing_device();
    let owner_account_id = owner_server.identity().account_id();
    let owner_staging_dir = tempfile::tempdir().unwrap();

    // ---- Member: a raw bound endpoint driving its own real
    // `ScopedRoomSessionRuntime` -- see this module's own doc for why.
    let member_dir = tempfile::tempdir().unwrap();
    let member_app = Arc::new(HubApp::open(Some(member_dir.path())).unwrap());
    let member_vault_password = VaultPassword::new("s23c2b-member");
    member_app
        .create_account(InitialVaultProtector::Password(&member_vault_password))
        .unwrap();
    let member_unlocked = member_app
        .unlock_local_device_password(&member_vault_password, 1)
        .unwrap();
    let member_node = with_timeout(member_unlocked.bind(EndpointMode::LocalOnly))
        .await
        .expect("bind the member's real endpoint");
    let (member_identity, member_device, member_endpoint) = member_node.into_runtime_parts();
    let member_account_id = member_identity.account_id();
    let member_blobs_dir = tempfile::tempdir().unwrap();
    let member_blobs = FilesystemBlobStore::load(member_blobs_dir.path())
        .await
        .unwrap();

    // ---- Owner authors a Space, a channel, its own writer lane, and one
    // message carrying one real attachment -- entirely locally, before any
    // network session exists.
    let space = owner_app
        .scoped_rooms()
        .create_space(&owner_device, "S23c2b Space", base_ms)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner_app
        .scoped_rooms()
        .create_channel(&owner_device, room_id, "general", base_ms + 10)
        .unwrap();
    owner_app
        .scoped_rooms()
        .ensure_writer_lane(&owner_device, room_id, channel_id, base_ms + 20)
        .unwrap();

    let source_dir = tempfile::tempdir().unwrap();
    let source_bytes: Vec<u8> = (0..9_000_u32).map(|index| (index % 251) as u8).collect();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "photo.bin",
        "application/octet-stream",
        &source_bytes,
    );
    let sent = with_timeout(owner_app.scoped_rooms().send_with_attachments(
        &owner_device,
        &owner_blobs,
        room_id,
        channel_id,
        "here is the file",
        vec![attachment],
        owner_staging_dir.path(),
        base_ms + 30,
    ))
    .await
    .expect("owner authors a message with one attachment");
    let owner_reference = message_attachment(
        &owner_app,
        &owner_device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .expect("owner's own local view already resolves its own attachment");
    let origin_operation_id = owner_reference.origin_operation_id;
    assert_eq!(owner_reference.state, ScopedAttachmentState::Available);

    // ---- Bootstrap genuine mutual membership entirely locally -- see this
    // module's own doc for why.
    owner_app.scoped_rooms().register_account_authority(
        member_app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    member_app.scoped_rooms().register_account_authority(
        owner_app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let ticket = owner_app
        .scoped_rooms()
        .invite(&owner_device, room_id, member_account_id, base_ms + 40)
        .unwrap();
    let space_ops = space_scope_operations_for_tests(owner_app.store(), room_id).unwrap();
    member_app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new(), Vec::new())
        .unwrap();
    let request = member_app
        .scoped_rooms()
        .request_join(&member_device, &ticket, base_ms + 50)
        .unwrap();
    let accept_op = member_app
        .scoped_rooms()
        .accept_join(&member_device, &ticket, request, base_ms + 50)
        .unwrap();
    let report = owner_app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    // Space membership alone grants no channel visibility -- the owner
    // must separately grant the member access to `channel_id` (ADR 0055
    // owner decision 20 also seals the channel's current epoch key to the
    // member's device in this same call, `include_history: true` so it
    // covers the message already sent above), or neither real sync nor
    // `messages()` would ever show the member anything in this channel.
    owner_app
        .scoped_rooms()
        .grant_channel_access(
            &owner_device,
            room_id,
            channel_id,
            member_account_id,
            accept_op.unsigned.operation_id,
            true,
            base_ms + 60,
        )
        .unwrap();

    // ---- The member's own `ScopedRoomSessionRuntime`, listening for real;
    // the owner dials it explicitly -- see this module's own doc for why
    // neither side's reconciliation loop can perform this first dial on its
    // own in `EndpointMode::LocalOnly`.
    let member_addr = member_endpoint.addr();
    let member_dialer =
        Arc::new(IrohScopedDialer::new(member_endpoint.clone())) as Arc<dyn ScopedDialer>;
    let member_listener = Arc::new(IrohScopedListener::bind(
        member_endpoint.clone(),
        ALPN_ROOM_SCOPED_SESSION,
    )) as Arc<dyn ScopedListener>;
    let member_sessions = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member_app),
        member_identity,
        Arc::clone(&member_device),
        member_dialer,
        member_listener,
    );

    let owner_dialer = IrohScopedDialer::new(owner_server.endpoint().clone());
    let link = with_timeout(owner_dialer.dial(member_addr, ALPN_ROOM_SCOPED_SESSION))
        .await
        .expect("owner dials the member's real endpoint");
    let handshake_now_ms = base_ms + 1_000;
    let session = with_timeout(scoped_session_initiate(
        &owner_app,
        link.clone(),
        room_id,
        &owner_device,
        handshake_now_ms,
    ))
    .await
    .expect("owner completes the S11a handshake as initiator");
    assert_eq!(session.visibility, ScopedSessionVisibility::Member);
    let owner_handle = with_timeout(establish_and_join_scoped_session(
        Arc::clone(&owner_app),
        link,
        session,
        Arc::clone(&owner_device),
        None,
        handshake_now_ms,
    ))
    .await
    .expect("owner's ordinary sync loop starts (both sides already members)");

    with_timeout(wait_for_connected_peer(
        &member_sessions,
        room_id,
        owner_account_id,
    ))
    .await;

    // ---- Real anti-entropy sync delivers the channel, its writer lane,
    // the channel epoch key grant and the message -- proving genuine sync,
    // not a manual import, is what leaves the member in `NotDownloaded`.
    with_timeout(wait_for(|| {
        message_attachment(
            &member_app,
            &member_device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .is_some_and(|reference| reference.state == ScopedAttachmentState::NotDownloaded)
    }))
    .await;

    // ---- The fetch use case itself, driven directly through its own free
    // function -- see this module's own doc for why.
    let member_fetch_guards = ScopedAttachmentFetchGuards::default();
    let outcome = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&member_app),
        &member_endpoint,
        &member_blobs,
        &member_sessions,
        &member_fetch_guards,
        &member_device,
        room_id,
        channel_id,
        sent.operation_id,
        origin_operation_id,
    ))
    .await
    .expect("member fetches the attachment from the owner over real iroh");
    assert_eq!(outcome.provider_account_id, Some(owner_account_id));
    assert_eq!(outcome.content_id, owner_reference.content_id);
    assert_eq!(
        outcome.ciphertext_blob_hash,
        owner_reference.ciphertext_blob_hash
    );
    assert_eq!(outcome.ciphertext_bytes, owner_reference.ciphertext_bytes);

    let member_reference_after_fetch = message_attachment(
        &member_app,
        &member_device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .expect("member still resolves its own attachment reference");
    assert_eq!(
        member_reference_after_fetch.state,
        ScopedAttachmentState::Available
    );

    // ---- Exporting on the member's own device reproduces the owner's
    // exact source bytes.
    let export_dir = tempfile::tempdir().unwrap();
    let destination = export_dir.path().join("exported.bin");
    let export_outcome = with_timeout(member_app.scoped_rooms().export_scoped_attachment(
        &member_device,
        &member_blobs,
        room_id,
        channel_id,
        origin_operation_id,
        &destination,
    ))
    .await
    .expect("member exports the fetched attachment");
    assert_eq!(export_outcome.file_bytes, source_bytes.len() as u64);
    assert_eq!(std::fs::read(&destination).unwrap(), source_bytes);

    // ---- Delete wins: once the owner tombstones the message (synced to
    // the member over the same still-live session), a fresh fetch attempt
    // for the identical reference -- even on this same member, which
    // already holds the bytes -- is refused, never silently treated as
    // "already available".
    owner_app
        .scoped_rooms()
        .delete_message(
            &owner_device,
            room_id,
            channel_id,
            sent.operation_id,
            base_ms + 2_000,
        )
        .unwrap();
    with_timeout(wait_for(|| {
        message_is_deleted(
            &member_app,
            &member_device,
            room_id,
            channel_id,
            sent.operation_id,
        )
    }))
    .await;

    let second_attempt = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&member_app),
        &member_endpoint,
        &member_blobs,
        &member_sessions,
        &member_fetch_guards,
        &member_device,
        room_id,
        channel_id,
        sent.operation_id,
        origin_operation_id,
    ))
    .await;
    assert!(
        matches!(
            second_attempt,
            Err(ScopedAttachmentFetchError::MessageDeleted)
        ),
        "{second_attempt:?}"
    );

    // ---- Cleanup.
    let _ = owner_handle.stop().await;
    let _ = member_sessions.shutdown().await;
    owner_content_runtime.shutdown().await;
    owner_server.shutdown().await.unwrap();
    with_timeout(member_endpoint.close()).await;
    with_timeout(owner_mailbox_endpoint.close()).await;
}
