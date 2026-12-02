//! ADR 0055 plan slice S23c2b end-to-end proof, in the spirit of
//! `crate::scoped_room::real_iroh_tests` (S14): a real transfer over real
//! Iroh (`EndpointMode::LocalOnly`), on a multi-threaded runtime, with every
//! wait bounded -- see that module's own doc for why (real endpoints need
//! real time; a bare endpoint id is unresolvable in `LocalOnly` from a cold
//! start; `ScopedRoomSessionRuntime`'s own inbound admission reads the real
//! clock directly). Gated `#[cfg(all(test, windows))]` at this file's own
//! `mod` declaration in `lib.rs`, matching every other real-iroh test in
//! this crate, all of which are windows-only. ADR 0055 plan slice S24b,
//! owner decision 22 adds a second, sibling test for the members-only Space
//! avatar, sharing this file's own owner/member/session setup
//! ([`RealIrohOwner`]/[`RealIrohMember`]/[`bootstrap_mutual_membership`]/
//! [`establish_real_scoped_session`]) rather than repeating it.
//!
//! ## Two different transports for two different roles
//!
//! The **owner** (the attachment's/avatar's provider) runs a real
//! [`AccountProtocolServer`] with content configured
//! (`start_with_content`), so [`crate::content_serve`]'s
//! own serve interception -- the scoped-attachment permit-consuming Blob
//! GET branch -- is genuinely exercised, not stubbed. The **member** (the
//! fetcher) never serves anything in either test, so it needs no content
//! server of its own; it runs a raw bound endpoint driving its own real
//! [`crate::scoped_room::ScopedRoomSessionRuntime`] directly -- the exact
//! layer [`crate::AccountAttachmentFetcher::fetch_scoped_attachment`]/
//! [`crate::AccountAttachmentFetcher::fetch_scoped_space_avatar`] depend on in
//! production, reached here without paying for every other background
//! runtime `AccountNetworkRuntime` also owns (mailbox polling, delivery
//! retry, route publication, ...), none of which either fetch use case
//! touches. [`crate::scoped_attachment_fetch::fetch_scoped_attachment_ciphertext`]/
//! [`crate::scoped_attachment_fetch::fetch_scoped_space_avatar_ciphertext`]
//! -- the free functions those methods forward to -- are called directly
//! for exactly that reason.
//!
//! ## Why the owner dials the member, not the other way around
//!
//! Neither side's own reconciliation loop can perform the *first* dial to
//! a bare endpoint id in `EndpointMode::LocalOnly` -- that mode binds no
//! discovery service at all, per `real_iroh_tests`'s own module doc, and
//! `ScopedRoomSessionRuntime`'s outbound attempt always dials a bare id
//! (`endpoint_addr_from_device_route(endpoint_id, None)`). Both tests
//! sidestep that the same way `real_iroh_tests` does: [`establish_real_scoped_session`]
//! drives one side's dial manually, with an address it already holds
//! directly (the member's own `endpoint.addr()`, obtained in-process, never
//! resolved over the network) -- here, the owner, driven through
//! `scoped_session_initiate`/`establish_and_join_scoped_session` exactly as
//! `real_iroh_tests` drives both of its own sides. The member's side of the
//! *same* link is picked up entirely by its own `ScopedRoomSessionRuntime`'s
//! ordinary inbound accept loop -- no bypass, no second code path, just the
//! production runtime doing what it already does for a real inbound link.
//!
//! Membership itself is bootstrapped locally
//! ([`bootstrap_mutual_membership`]: register mutual authorities, invite,
//! request/accept join, import the acceptance) rather than over the
//! network -- `account_protocol_server::sibling_protocol_tests`'s own
//! `scoped_alpn_accepts_a_local_only_session` shape. Neither test's own
//! focus is the S11b2 join exchange; ADR 0055 plan slice S14's real-iroh
//! test already proves that end to end, and re-driving it here would prove
//! nothing new while adding real network time to every run. Once both sides
//! already show mutual membership, `establish_and_join_scoped_session`
//! classifies both peers as `Member` and starts the ordinary sync loop
//! directly -- the exact real anti-entropy pass that then delivers whatever
//! each test's own scope needs to the member, proving genuine sync (not a
//! manual import) is what leaves it in `NotDownloaded`/unavailable for its
//! one attachment or avatar.
//!
//! ## What the attachment test proves, and what it does not
//!
//! Proves: an owner posts a message with a real attachment; a member with
//! channel access, having received that message over a real sync session,
//! fetches the attachment through
//! [`crate::scoped_attachment_fetch::fetch_scoped_attachment_ciphertext`]
//! from the owner over a real Blob GET; the member's own projection flips to
//! `Available`; exporting it on the member's device reproduces the owner's
//! exact source bytes. Then, delete-wins end to end: once the owner deletes
//! the message (synced to the member over the same still-live session), a
//! second fetch attempt for the identical reference -- on this same member,
//! which already holds the bytes -- is refused with
//! [`crate::ScopedAttachmentFetchError::MessageDeleted`], never treated as
//! "already available". That the deleted file then leaves the member's disk
//! (P6-S4) is `deleted_release_tests`'.
//!
//! Does not prove: `AccountAttachmentFetcher::fetch_scoped_attachment` itself
//! (a five-line forwarder resolving `self.content_blobs()`/`self.signing_device()`
//! before calling the exact same free function this test calls directly --
//! see this module's own "Two different transports" section for why); more
//! than one connected peer, or a peer that refuses a permit (S23c2a's own
//! sync-loop tests already cover the permit exchange's own refusal/timeout
//! paths in memory).
//!
//! ## What the Space-avatar test proves, and what it does not (ADR 0055
//! plan slice S24b, owner decision 22)
//!
//! Proves: an owner sets a real PNG Space avatar; a member, having received
//! the `SPACE_AVATAR_SET` governance operation over the same real sync
//! session (Space membership alone, no channel involved), fetches its
//! ciphertext through [`crate::scoped_attachment_fetch::fetch_scoped_space_avatar_ciphertext`]
//! over a real Blob GET; the member's own `space_avatar_image` then
//! decrypts and verifies the exact bytes the owner set. Then (test round 1,
//! T9) the owner clears the avatar, and the same session brings the member
//! a Space with no avatar: no reference, no image, none in its Space list.
//!
//! Does not prove: `AccountAttachmentFetcher::fetch_scoped_space_avatar` itself
//! (the same kind of thin forwarder the attachment test's own "does not
//! prove" section already excludes, for the same reason); a replaced or
//! cleared avatar's stale operation being refused `NOT_LIVE` over a real
//! session (`scoped_room::sync_tests`'s own in-memory permit tests already
//! cover every refusal reason, including that one).

use std::{future::Future, sync::Arc, time::Duration};

use hub_core::{
    ALPN_ROOM_SCOPED_SESSION,
    content::ContentFileName,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_operation::SignedRoomScopedOperation,
    wire::ContentType,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointConfig, EndpointMode, FilesystemBlobStore, IrohEndpoint, IrohScopedDialer,
    IrohScopedListener, ScopedDialer, ScopedListener,
};
use iroh::SecretKey;

use crate::{
    AccountContentRuntimeConfig, AccountProtocolServer, ContentResourceCondition,
    ContentResourceSignals, ContentServePolicyRuntime, HubApp, InitialVaultProtector,
    ScopedAttachmentFetchError, ScopedAttachmentState, ScopedMessageAttachmentReference,
    ScopedMessageContent, ScopedMessagePageRequest, ScopedOutgoingAttachment,
    ScopedSessionVisibility, ScopedSyncHandle,
    account_network_runtime::ChannelScopedListener,
    establish_and_join_scoped_session,
    scoped_attachment_fetch::{
        ScopedAttachmentFetchGuards, fetch_scoped_attachment_ciphertext,
        fetch_scoped_space_avatar_ciphertext,
    },
    scoped_room::{
        ScopedRoomSessionRuntime,
        test_support::{ScopedSessionFanout, space_scope_operations_for_tests},
    },
    scoped_session_initiate,
};

/// Bound on every discrete, finite network operation this test awaits.
/// Copied in spirit from `real_iroh_tests::OPERATION_TIMEOUT`.
const OPERATION_TIMEOUT: Duration = Duration::from_secs(30);

mod downloads;

/// Hard ceiling (real time) on this file's own polling waits.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(90);

/// A 1 x 1 RGBA PNG, a sticker source.
const STICKER_PNG: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 100, 96, 248, 95, 15, 0, 2,
    135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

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
/// `real_iroh_tests::with_timeout`, but boxed and polled in place: an async fn
/// holds `future` twice, as its argument and in the timeout, and these tests'
/// futures outgrew a 2 MiB test thread with every await doing so.
fn with_timeout<F: Future>(future: F) -> impl Future<Output = F::Output> {
    let mut bounded = Box::pin(tokio::time::timeout(OPERATION_TIMEOUT, future));
    std::future::poll_fn(move |context| {
        bounded
            .as_mut()
            .poll(context)
            .map(|output| output.expect("operation must not hang past the test's timeout bound"))
    })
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

/// How many connections `endpoint` has opened, either way, since it was bound.
fn connections_opened(endpoint: &IrohEndpoint) -> u64 {
    endpoint.metrics().socket.num_conns_opened.get()
}

/// Binds a throwaway `LocalOnly` endpoint purely to derive a
/// a mailbox route from its own address -- neither test in this file
/// actually exercises mailbox delivery, matching
/// `account_network_runtime::publication_tests`'s own `mailbox` helper.
async fn mailbox_route(marker: u8) -> IrohEndpoint {
    EndpointConfig::new(
        SecretKey::from_bytes(&[marker; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .expect("bind throwaway mailbox endpoint")
}

/// One real, network-bound Space owner: a real account-identity endpoint,
/// router and content-serve interception, so the provider half of whatever
/// this test transfers is genuinely exercised end to end, never stubbed.
/// Shared by every real-iroh test in this file (ADR 0055 plan slices S23c2b
/// and S24b) -- see this module's own "Two different transports" doc.
/// `_dir`/`_blobs_dir` are held only to keep their temp directories alive
/// for this value's own lifetime; neither is read back from directly.
struct RealIrohOwner {
    _dir: tempfile::TempDir,
    _blobs_dir: tempfile::TempDir,
    app: Arc<HubApp>,
    server: AccountProtocolServer,
    content_runtime: ContentServePolicyRuntime,
    device: Arc<DeviceKeyBundle>,
    account_id: AccountId,
    blobs: FilesystemBlobStore,
    staging_dir: tempfile::TempDir,
    mailbox_endpoint: IrohEndpoint,
}

/// Binds a throwaway mailbox endpoint, then a real account-identity
/// endpoint/router/content-serve. `mailbox_marker` seeds the throwaway
/// mailbox endpoint's own secret key -- distinct per test so two tests in
/// this file never collide on identity, matching how this file's own
/// `dial_pair`-style seeds already stay distinct per call site elsewhere in
/// this crate's sibling test modules.
async fn spawn_real_iroh_owner(mailbox_marker: u8) -> RealIrohOwner {
    spawn_real_iroh_owner_with_seed(mailbox_marker, None).await
}

async fn spawn_real_iroh_owner_with_seed(mailbox_marker: u8, seed: Option<&str>) -> RealIrohOwner {
    let dir = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    match seed {
        Some(seed) => app.create_seeded_account_fixture(seed, InitialVaultProtector::WindowsUser),
        None => app.create_account(InitialVaultProtector::WindowsUser),
    }
    .unwrap();
    let mailbox_endpoint = with_timeout(mailbox_route(mailbox_marker)).await;
    let allowed_signals = ContentResourceSignals {
        network: ContentResourceCondition::Allowed,
        battery: ContentResourceCondition::Allowed,
    };
    let (_signals, signals_rx) = tokio::sync::watch::channel(allowed_signals);
    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let content = AccountContentRuntimeConfig::new(blobs.clone(), signals_rx);
    let (server, content_runtime) = with_timeout(AccountProtocolServer::start_with_content(
        Arc::clone(&app),
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
        &content,
    ))
    .await
    .expect("start the owner's real account protocol server with content");
    let device = server.shared_signing_device();
    let account_id = server.identity().account_id();
    let staging_dir = tempfile::tempdir().unwrap();
    RealIrohOwner {
        _dir: dir,
        _blobs_dir: blobs_dir,
        app,
        server,
        content_runtime,
        device,
        account_id,
        blobs,
        staging_dir,
        mailbox_endpoint,
    }
}

/// One real, network-bound fetcher: a raw bound endpoint driving its own
/// real [`ScopedRoomSessionRuntime`] directly -- see this module's own "Two
/// different transports" doc for why this side needs no content server or
/// account protocol server of its own. `_dir`/`_blobs_dir` are held only to
/// keep their temp directories alive for this value's own lifetime.
struct RealIrohMember {
    _dir: tempfile::TempDir,
    _blobs_dir: tempfile::TempDir,
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    account_id: AccountId,
    endpoint: IrohEndpoint,
    blobs: FilesystemBlobStore,
    sessions: ScopedRoomSessionRuntime,
}

/// Creates the member's account and binds its own real `LocalOnly` endpoint,
/// then spawns its own [`ScopedRoomSessionRuntime`] listening on it --
/// ready to accept the owner's inbound dial in [`establish_real_scoped_session`].
async fn spawn_real_iroh_member(password: &str) -> RealIrohMember {
    spawn_real_iroh_member_with_fanout(password, ScopedSessionFanout::default()).await
}

/// [`spawn_real_iroh_member`] with explicit fan-out limits for the member's
/// own runtime -- the S27 targeted-dial test runs every runtime accept-only
/// (see [`accept_only_fanout`]).
async fn spawn_real_iroh_member_with_fanout(
    password: &str,
    fanout: ScopedSessionFanout,
) -> RealIrohMember {
    spawn_real_iroh_member_with_seed(password, fanout, None).await
}

async fn spawn_real_iroh_member_with_seed(
    password: &str,
    fanout: ScopedSessionFanout,
    seed: Option<&str>,
) -> RealIrohMember {
    let dir = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    let vault_password = VaultPassword::new(password);
    let protector = InitialVaultProtector::Password(&vault_password);
    match seed {
        Some(seed) => app.create_seeded_account_fixture(seed, protector),
        None => app.create_account(protector),
    }
    .unwrap();
    let unlocked = app
        .unlock_local_device_password(&vault_password, 1)
        .unwrap();
    let node = with_timeout(unlocked.bind(EndpointMode::LocalOnly))
        .await
        .expect("bind the member's real endpoint");
    let (identity, device, endpoint) = node.into_runtime_parts();
    let account_id = identity.account_id();
    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();

    let dialer = Arc::new(IrohScopedDialer::new(endpoint.clone())) as Arc<dyn ScopedDialer>;
    let listener = Arc::new(IrohScopedListener::bind(
        endpoint.clone(),
        ALPN_ROOM_SCOPED_SESSION,
    )) as Arc<dyn ScopedListener>;
    let sessions = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&app),
        identity,
        Arc::clone(&device),
        dialer,
        listener,
        fanout,
    );

    RealIrohMember {
        _dir: dir,
        _blobs_dir: blobs_dir,
        app,
        device,
        account_id,
        endpoint,
        blobs,
        sessions,
    }
}

/// Fan-out limits for a runtime that never dials on its own
/// (`outbound_target_per_room: 0`) but still accepts inbound sessions and
/// still honours [`ScopedRoomSessionRuntime::ensure_session_with`], which
/// ignores the fan-out target by design. With every runtime in the S27
/// targeted-dial test built this way, each session in it is either one of
/// this file's explicit helper dials or the targeted dial under test.
fn accept_only_fanout() -> ScopedSessionFanout {
    ScopedSessionFanout {
        outbound_target_per_room: 0,
        ..ScopedSessionFanout::default()
    }
}

/// Spawns `owner`'s own [`ScopedRoomSessionRuntime`] on its real server,
/// wired exactly as `AccountNetworkRuntime::start_backgrounds` wires it in
/// production: the server's own scoped-ALPN inbound channel through
/// [`ChannelScopedListener`], dialing from the server's endpoint. Only a test
/// that needs the owner to *accept* a scoped dial calls this; the owner's
/// inbound receiver can be taken once.
fn spawn_owner_scoped_runtime(
    owner: &RealIrohOwner,
    fanout: ScopedSessionFanout,
) -> ScopedRoomSessionRuntime {
    let inbound = owner
        .server
        .take_scoped_room_inbound_sessions()
        .expect("the owner's scoped inbound receiver is taken once, here");
    ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.server.identity(),
        Arc::clone(&owner.device),
        Arc::new(IrohScopedDialer::new(owner.server.endpoint().clone())) as Arc<dyn ScopedDialer>,
        Arc::new(ChannelScopedListener::new(inbound)) as Arc<dyn ScopedListener>,
        fanout,
    )
}

/// Mutual membership only -- no channel: registers each side's account
/// authority with the other, then invites and admits `member` into
/// `room_id`'s Space, entirely locally (see this module's own "Why the
/// owner dials the member" doc for why no network round is used here).
/// `owner` must already have authored `room_id`'s own `SPACE_CREATED`.
/// Returns `member`'s own signed `TARGET_INVITE_ACCEPTED` operation -- a
/// channel-access test needs its operation id; the avatar test needs
/// nothing further from it.
fn bootstrap_mutual_membership(
    owner: &RealIrohOwner,
    member: &RealIrohMember,
    room_id: RoomId,
    base_ms: u64,
) -> SignedRoomScopedOperation {
    bootstrap_member_account(
        owner,
        &member.app,
        &member.device,
        member.account_id,
        room_id,
        base_ms,
    )
}

fn bootstrap_member_account(
    owner: &RealIrohOwner,
    member_app: &Arc<HubApp>,
    member_device: &DeviceKeyBundle,
    member_account_id: AccountId,
    room_id: RoomId,
    base_ms: u64,
) -> SignedRoomScopedOperation {
    owner.app.scoped_rooms().register_account_authority(
        member_app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    member_app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, member_account_id, base_ms + 40)
        .unwrap();
    let space_ops = space_scope_operations_for_tests(owner.app.store(), room_id).unwrap();
    member_app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new())
        .unwrap();
    let request = member_app
        .scoped_rooms()
        .request_join(member_device, &ticket, base_ms + 50)
        .unwrap();
    let accept_op = member_app
        .scoped_rooms()
        .accept_join(member_device, &ticket, request, base_ms + 50)
        .unwrap();
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));
    accept_op
}

/// Owner dials member's real endpoint and completes the S11a handshake as
/// initiator; member's side is picked up by its own `ScopedRoomSessionRuntime`'s
/// ordinary inbound accept loop -- see this module's own "Why the owner
/// dials the member" doc. Waits until the member's own runtime reports the
/// resulting session live before returning the owner's handle, so a caller
/// can rely on real anti-entropy already being underway the moment this
/// returns.
async fn establish_real_scoped_session(
    owner: &RealIrohOwner,
    member: &RealIrohMember,
    room_id: RoomId,
    handshake_now_ms: u64,
) -> ScopedSyncHandle {
    let member_addr = member.endpoint.addr();
    let owner_dialer = IrohScopedDialer::new(owner.server.endpoint().clone());
    let link = with_timeout(owner_dialer.dial(member_addr, ALPN_ROOM_SCOPED_SESSION))
        .await
        .expect("owner dials the member's real endpoint");
    let session = with_timeout(scoped_session_initiate(
        &owner.app,
        link.clone(),
        room_id,
        &owner.device,
        handshake_now_ms,
    ))
    .await
    .expect("owner completes the S11a handshake as initiator");
    assert_eq!(session.visibility, ScopedSessionVisibility::Member);
    let owner_handle = with_timeout(establish_and_join_scoped_session(
        Arc::clone(&owner.app),
        link,
        session,
        Arc::clone(&owner.device),
        None,
        handshake_now_ms,
    ))
    .await
    .expect("owner's ordinary sync loop starts (both sides already members)");

    with_timeout(wait_for_connected_peer(
        &member.sessions,
        room_id,
        owner.account_id,
    ))
    .await;
    owner_handle
}

/// Like [`establish_real_scoped_session`], but between two ordinary
/// [`RealIrohMember`]s rather than a [`RealIrohOwner`]/[`RealIrohMember`]
/// pair -- ADR 0055 plan slice S27's own targeted-fetch test needs a relay
/// member genuinely connected to the fetcher over real iroh, with neither
/// one a content-serving owner. `dialer` plays the same role
/// [`establish_real_scoped_session`]'s own `owner` does (dials `target`'s
/// real, in-process-known address; the responder's side is picked up
/// entirely by `target`'s own `ScopedRoomSessionRuntime` accept loop) --
/// see that function's own "Why the owner dials the member" doc, which
/// applies identically here: `EndpointMode::LocalOnly` cannot discover
/// either side's bare endpoint id on its own.
async fn establish_real_scoped_session_between_members(
    dialer: &RealIrohMember,
    target: &RealIrohMember,
    room_id: RoomId,
    handshake_now_ms: u64,
) -> ScopedSyncHandle {
    let target_addr = target.endpoint.addr();
    let dialer_link = IrohScopedDialer::new(dialer.endpoint.clone());
    let link = with_timeout(dialer_link.dial(target_addr, ALPN_ROOM_SCOPED_SESSION))
        .await
        .expect("dialer dials the target's real endpoint");
    let session = with_timeout(scoped_session_initiate(
        &dialer.app,
        link.clone(),
        room_id,
        &dialer.device,
        handshake_now_ms,
    ))
    .await
    .expect("dialer completes the S11a handshake as initiator");
    assert_eq!(session.visibility, ScopedSessionVisibility::Member);
    let dialer_handle = with_timeout(establish_and_join_scoped_session(
        Arc::clone(&dialer.app),
        link,
        session,
        Arc::clone(&dialer.device),
        None,
        handshake_now_ms,
    ))
    .await
    .expect("dialer's ordinary sync loop starts (both sides already members)");

    with_timeout(wait_for_connected_peer(
        &target.sessions,
        room_id,
        dialer.account_id,
    ))
    .await;
    dialer_handle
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

/// A deterministic 2x3 RGBA8 PNG, distinct per `marker`. Copied from
/// `scoped_room::space_avatar_tests`'s own identically-named helper.
fn avatar_png(marker: u8) -> Vec<u8> {
    use image::ImageEncoder;

    let mut encoded = Vec::new();
    image::codecs::png::PngEncoder::new(&mut encoded)
        .write_image(&[marker; 24], 2, 3, image::ExtendedColorType::Rgba8)
        .expect("encode deterministic avatar png");
    encoded
}

#[path = "scoped_attachment_fetch_tests/sibling_avatar_tests.rs"]
mod sibling_avatar_tests;

#[path = "scoped_attachment_fetch_tests/departed_author_tests.rs"]
mod departed_author_tests;

#[path = "scoped_attachment_fetch_tests/false_holder_tests.rs"]
mod false_holder_tests;

#[path = "scoped_attachment_fetch_tests/author_device_tests.rs"]
mod author_device_tests;

#[path = "scoped_attachment_fetch_tests/own_device_tests.rs"]
mod own_device_tests;

#[path = "scoped_attachment_fetch_tests/mirror_tests.rs"]
mod mirror_tests;

#[path = "scoped_attachment_fetch_tests/transfer_bench.rs"]
mod transfer_bench;

#[path = "scoped_attachment_fetch_tests/deleted_release_tests.rs"]
mod deleted_release_tests;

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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn member_fetches_reseeded_attachment_from_non_friend_after_author_goes_offline() {
    static LOGGING: std::sync::Once = std::sync::Once::new();
    LOGGING.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter("hub_app=info,hub_net=info,iroh_blobs=warn")
            .with_test_writer()
            .try_init();
    });
    let author = with_timeout(spawn_real_iroh_owner(0xD7)).await;
    let relay = with_timeout(spawn_real_iroh_owner(0xD8)).await;
    let fetcher = with_timeout(spawn_real_iroh_member_with_fanout(
        "reseed-c",
        accept_only_fanout(),
    ))
    .await;
    let relay_sessions = spawn_owner_scoped_runtime(&relay, accept_only_fanout());
    // All authored offsets must precede wall time: serving leases use real
    // time and rightly reject a future local ledger timestamp.
    let base_ms = test_now_ms().saturating_sub(1_000);
    let room_id = author
        .app
        .scoped_rooms()
        .create_space(&author.device, "Reseed", base_ms)
        .unwrap()
        .room_id;
    let channel_id = author
        .app
        .scoped_rooms()
        .create_channel(&author.device, room_id, "files", base_ms + 10)
        .unwrap();
    let relay_join = bootstrap_member_account(
        &author,
        &relay.app,
        &relay.device,
        relay.account_id,
        room_id,
        base_ms + 20,
    );
    relay.app.scoped_rooms().register_account_authority(
        fetcher
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    fetcher.app.scoped_rooms().register_account_authority(
        relay
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let fetcher_join = bootstrap_mutual_membership(&author, &fetcher, room_id, base_ms + 100);
    for (account_id, membership_operation_id, now_ms) in [
        (
            relay.account_id,
            relay_join.unsigned.operation_id,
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
    let bytes: Vec<_> = (0..9_000_u32).map(|index| (index % 251) as u8).collect();
    let sent = with_timeout(author.app.scoped_rooms().send_with_attachments(
        &author.device,
        &author.blobs,
        room_id,
        channel_id,
        "reseed this file",
        vec![outgoing_attachment(
            source.path(),
            "reseed.bin",
            "application/octet-stream",
            &bytes,
        )],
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
    let dialer = IrohScopedDialer::new(author.server.endpoint().clone());
    let link = with_timeout(dialer.dial(relay.server.endpoint().addr(), ALPN_ROOM_SCOPED_SESSION))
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
    let author_relay = with_timeout(establish_and_join_scoped_session(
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
        &relay_sessions,
        room_id,
        author.account_id,
    ))
    .await;
    let author_fetcher =
        establish_real_scoped_session(&author, &fetcher, room_id, test_now_ms()).await;
    with_timeout(wait_for(|| {
        [&relay.app, &fetcher.app]
            .into_iter()
            .zip([&relay.device, &fetcher.device])
            .all(|(app, device)| {
                message_attachment(app, device, room_id, channel_id, sent.operation_id).is_some_and(
                    |reference| reference.state == ScopedAttachmentState::NotDownloaded,
                )
            })
    }))
    .await;
    let relay_guards = ScopedAttachmentFetchGuards::default();
    let downloaded = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&relay.app),
        relay.server.endpoint(),
        &relay.blobs,
        &relay_sessions,
        &relay_guards,
        &relay.device,
        room_id,
        channel_id,
        sent.operation_id,
        reference.origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(&reference)),
    ))
    .await
    .expect("B fetches the author's ciphertext");
    assert_eq!(downloaded.provider_account_id, Some(author.account_id));
    let owners = relay
        .app
        .store()
        .physical_blobs()
        .owners(
            hub_store::PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes()),
            hub_store::MAX_PHYSICAL_BLOB_OWNERS,
        )
        .unwrap();
    assert!(owners.iter().any(|owner| matches!(owner.kind, hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy(id) if id == reference.content_id)));
    let current = relay.app.store().content_resource_policy().get().unwrap();
    let mut policy = current.policy;
    policy.enabled = true;
    policy.paused = false;
    crate::replace_content_resource_policy(&relay.app, current.revision, policy).unwrap();
    let relay_fetcher =
        establish_real_scoped_session(&relay, &fetcher, room_id, test_now_ms()).await;
    assert!(
        relay
            .app
            .project_account(relay.account_id, test_now_ms())
            .unwrap()
            .contacts
            .is_empty()
    );
    assert!(
        fetcher
            .app
            .project_account(fetcher.account_id, test_now_ms())
            .unwrap()
            .contacts
            .is_empty()
    );
    let author_endpoint = author.server.endpoint().clone();
    let _ = author_relay.stop().await;
    let _ = author_fetcher.stop().await;
    author.content_runtime.shutdown().await;
    with_timeout(author.server.shutdown()).await.unwrap();
    with_timeout(author_endpoint.close()).await;
    let deadline = tokio::time::Instant::now() + OPERATION_TIMEOUT;
    loop {
        let peers = fetcher.sessions.connected_peers(room_id).await;
        if peers == vec![relay.account_id] {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "C must retain only its live session to B, got {peers:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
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
    .expect("C fetches B's copy while A is offline without being B's friend");
    assert_eq!(fetched.provider_account_id, Some(relay.account_id));
    let export = tempfile::tempdir().unwrap();
    let destination = export.path().join("reseeded.bin");
    with_timeout(fetcher.app.scoped_rooms().export_scoped_attachment(
        &fetcher.device,
        &fetcher.blobs,
        room_id,
        channel_id,
        reference.origin_operation_id,
        &destination,
    ))
    .await
    .unwrap();
    assert_eq!(std::fs::read(destination).unwrap(), bytes);
    let _ = relay_fetcher.stop().await;
    let _ = relay_sessions.shutdown().await;
    let _ = fetcher.sessions.shutdown().await;
    relay.content_runtime.shutdown().await;
    with_timeout(relay.server.shutdown()).await.unwrap();
    with_timeout(fetcher.endpoint.close()).await;
    with_timeout(author.mailbox_endpoint.close()).await;
    with_timeout(relay.mailbox_endpoint.close()).await;
}

/// P-ATTACHMENT-SWARM, the announced-first variant of the targeted-dial
/// test: B fetches the author A's attachment and, resharing, announces its
/// copy to C over their session; C, connected to both, takes the attachment
/// from B rather than from its author.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn member_fetches_from_a_peer_that_announced_the_attachment_before_its_author() {
    let author = with_timeout(spawn_real_iroh_owner(0xF7)).await;
    let relay = with_timeout(spawn_real_iroh_owner(0xF8)).await;
    let fetcher = with_timeout(spawn_real_iroh_member_with_fanout(
        "announced-c",
        accept_only_fanout(),
    ))
    .await;
    let relay_sessions = spawn_owner_scoped_runtime(&relay, accept_only_fanout());
    // All authored offsets must precede wall time: serving leases use real
    // time and rightly reject a future local ledger timestamp.
    let base_ms = test_now_ms().saturating_sub(1_000);
    let room_id = author
        .app
        .scoped_rooms()
        .create_space(&author.device, "Announced", base_ms)
        .unwrap()
        .room_id;
    let channel_id = author
        .app
        .scoped_rooms()
        .create_channel(&author.device, room_id, "files", base_ms + 10)
        .unwrap();
    let relay_join = bootstrap_member_account(
        &author,
        &relay.app,
        &relay.device,
        relay.account_id,
        room_id,
        base_ms + 20,
    );
    relay.app.scoped_rooms().register_account_authority(
        fetcher
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    fetcher.app.scoped_rooms().register_account_authority(
        relay
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let fetcher_join = bootstrap_mutual_membership(&author, &fetcher, room_id, base_ms + 100);
    for (account_id, membership_operation_id, now_ms) in [
        (
            relay.account_id,
            relay_join.unsigned.operation_id,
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
    let bytes: Vec<_> = (0..9_000_u32).map(|index| (index % 251) as u8).collect();
    let sent = with_timeout(author.app.scoped_rooms().send_with_attachments(
        &author.device,
        &author.blobs,
        room_id,
        channel_id,
        "reseed this file",
        vec![outgoing_attachment(
            source.path(),
            "reseed.bin",
            "application/octet-stream",
            &bytes,
        )],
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
    let dialer = IrohScopedDialer::new(author.server.endpoint().clone());
    let link = with_timeout(dialer.dial(relay.server.endpoint().addr(), ALPN_ROOM_SCOPED_SESSION))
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
    let author_relay = with_timeout(establish_and_join_scoped_session(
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
        &relay_sessions,
        room_id,
        author.account_id,
    ))
    .await;
    let author_fetcher =
        establish_real_scoped_session(&author, &fetcher, room_id, test_now_ms()).await;
    with_timeout(wait_for(|| {
        [&relay.app, &fetcher.app]
            .into_iter()
            .zip([&relay.device, &fetcher.device])
            .all(|(app, device)| {
                message_attachment(app, device, room_id, channel_id, sent.operation_id).is_some_and(
                    |reference| reference.state == ScopedAttachmentState::NotDownloaded,
                )
            })
    }))
    .await;
    let current = relay.app.store().content_resource_policy().get().unwrap();
    let mut policy = current.policy;
    policy.enabled = true;
    policy.paused = false;
    crate::replace_content_resource_policy(&relay.app, current.revision, policy).unwrap();
    let relay_fetcher =
        establish_real_scoped_session(&relay, &fetcher, room_id, test_now_ms()).await;
    let relay_guards = ScopedAttachmentFetchGuards::default();
    let downloaded = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&relay.app),
        relay.server.endpoint(),
        &relay.blobs,
        &relay_sessions,
        &relay_guards,
        &relay.device,
        room_id,
        channel_id,
        sent.operation_id,
        reference.origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(&reference)),
    ))
    .await
    .expect("B fetches the author's ciphertext");
    assert_eq!(downloaded.provider_account_id, Some(author.account_id));
    let owners = relay
        .app
        .store()
        .physical_blobs()
        .owners(
            hub_store::PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes()),
            hub_store::MAX_PHYSICAL_BLOB_OWNERS,
        )
        .unwrap();
    assert!(owners.iter().any(|owner| matches!(owner.kind, hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy(id) if id == reference.content_id)));
    // B's notice reaches C within its batch: C now asks B first, although
    // the author is connected too.
    with_timeout(wait_for(|| {
        fetcher
            .app
            .scoped_rooms()
            .announced_attachment_holders(room_id, reference.content_id)
            .contains(&relay.account_id)
    }))
    .await;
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
    .expect("C fetches the copy B announced");
    assert_eq!(fetched.provider_account_id, Some(relay.account_id));
    let export = tempfile::tempdir().unwrap();
    let destination = export.path().join("announced.bin");
    with_timeout(fetcher.app.scoped_rooms().export_scoped_attachment(
        &fetcher.device,
        &fetcher.blobs,
        room_id,
        channel_id,
        reference.origin_operation_id,
        &destination,
    ))
    .await
    .unwrap();
    assert_eq!(std::fs::read(destination).unwrap(), bytes);
    let _ = relay_fetcher.stop().await;
    let _ = author_relay.stop().await;
    let _ = author_fetcher.stop().await;
    author.content_runtime.shutdown().await;
    with_timeout(author.server.shutdown()).await.unwrap();
    let _ = relay_sessions.shutdown().await;
    let _ = fetcher.sessions.shutdown().await;
    relay.content_runtime.shutdown().await;
    with_timeout(relay.server.shutdown()).await.unwrap();
    with_timeout(fetcher.endpoint.close()).await;
    with_timeout(author.mailbox_endpoint.close()).await;
    with_timeout(relay.mailbox_endpoint.close()).await;
}

/// P-ATTACHMENT-SWARM: an attachment of several 256 KiB ranges, held by its
/// author A and by B, who fetched a copy and reshares it, reaches C from both
/// at once over real Iroh, and its bytes come out exact.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn member_fetches_a_large_attachment_in_ranges_from_two_holders() {
    let author = with_timeout(spawn_real_iroh_owner(0xE7)).await;
    let relay = with_timeout(spawn_real_iroh_owner(0xE8)).await;
    let fetcher = with_timeout(spawn_real_iroh_member_with_fanout(
        "swarm-c",
        accept_only_fanout(),
    ))
    .await;
    let relay_sessions = spawn_owner_scoped_runtime(&relay, accept_only_fanout());
    // All authored offsets must precede wall time: serving leases use real
    // time and rightly reject a future local ledger timestamp.
    let base_ms = test_now_ms().saturating_sub(1_000);
    let room_id = author
        .app
        .scoped_rooms()
        .create_space(&author.device, "Swarm", base_ms)
        .unwrap()
        .room_id;
    let channel_id = author
        .app
        .scoped_rooms()
        .create_channel(&author.device, room_id, "files", base_ms + 10)
        .unwrap();
    let relay_join = bootstrap_member_account(
        &author,
        &relay.app,
        &relay.device,
        relay.account_id,
        room_id,
        base_ms + 20,
    );
    relay.app.scoped_rooms().register_account_authority(
        fetcher
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    fetcher.app.scoped_rooms().register_account_authority(
        relay
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let fetcher_join = bootstrap_mutual_membership(&author, &fetcher, room_id, base_ms + 100);
    for (account_id, membership_operation_id, now_ms) in [
        (
            relay.account_id,
            relay_join.unsigned.operation_id,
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
    // Four ranges and a little more: holders serve it in parallel.
    let bytes: Vec<_> = (0..(4 * 262_144 + 300_u32))
        .map(|index| (index % 251) as u8)
        .collect();
    let sent = with_timeout(author.app.scoped_rooms().send_with_attachments(
        &author.device,
        &author.blobs,
        room_id,
        channel_id,
        "a file in ranges",
        vec![outgoing_attachment(
            source.path(),
            "ranges.bin",
            "application/octet-stream",
            &bytes,
        )],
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
    let dialer = IrohScopedDialer::new(author.server.endpoint().clone());
    let link = with_timeout(dialer.dial(relay.server.endpoint().addr(), ALPN_ROOM_SCOPED_SESSION))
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
    let author_relay = with_timeout(establish_and_join_scoped_session(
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
        &relay_sessions,
        room_id,
        author.account_id,
    ))
    .await;
    let author_fetcher =
        establish_real_scoped_session(&author, &fetcher, room_id, test_now_ms()).await;
    with_timeout(wait_for(|| {
        [&relay.app, &fetcher.app]
            .into_iter()
            .zip([&relay.device, &fetcher.device])
            .all(|(app, device)| {
                message_attachment(app, device, room_id, channel_id, sent.operation_id).is_some_and(
                    |reference| reference.state == ScopedAttachmentState::NotDownloaded,
                )
            })
    }))
    .await;
    // Every range a holder serves rides one connection: a dial per range costs the
    // holder a handshake each, which its router sheds past a per-second budget.
    let relay_opened = connections_opened(relay.server.endpoint());
    let relay_guards = ScopedAttachmentFetchGuards::default();
    let downloaded = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&relay.app),
        relay.server.endpoint(),
        &relay.blobs,
        &relay_sessions,
        &relay_guards,
        &relay.device,
        room_id,
        channel_id,
        sent.operation_id,
        reference.origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(&reference)),
    ))
    .await
    .expect("B fetches the author's ciphertext in ranges");
    assert_eq!(downloaded.provider_account_id, Some(author.account_id));
    assert_eq!(
        connections_opened(relay.server.endpoint()) - relay_opened,
        1,
        "B fetches all five ranges over one connection to the author"
    );
    let owners = relay
        .app
        .store()
        .physical_blobs()
        .owners(
            hub_store::PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes()),
            hub_store::MAX_PHYSICAL_BLOB_OWNERS,
        )
        .unwrap();
    assert!(owners.iter().any(|owner| matches!(owner.kind, hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy(id) if id == reference.content_id)));
    let current = relay.app.store().content_resource_policy().get().unwrap();
    let mut policy = current.policy;
    policy.enabled = true;
    policy.paused = false;
    crate::replace_content_resource_policy(&relay.app, current.revision, policy).unwrap();
    let relay_fetcher =
        establish_real_scoped_session(&relay, &fetcher, room_id, test_now_ms()).await;
    assert!(
        relay
            .app
            .project_account(relay.account_id, test_now_ms())
            .unwrap()
            .contacts
            .is_empty()
    );
    assert!(
        fetcher
            .app
            .project_account(fetcher.account_id, test_now_ms())
            .unwrap()
            .contacts
            .is_empty()
    );
    let deadline = tokio::time::Instant::now() + OPERATION_TIMEOUT;
    loop {
        let mut peers = fetcher.sessions.connected_peers(room_id).await;
        peers.sort();
        let mut both = vec![author.account_id, relay.account_id];
        both.sort();
        if peers == both {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "C must hold sessions to A and B, got {peers:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let fetcher_opened = connections_opened(&fetcher.endpoint);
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
    .expect("C fetches the ciphertext from A and B");
    assert!(
        connections_opened(&fetcher.endpoint) - fetcher_opened <= 2,
        "C opens at most one connection to each of its two holders"
    );
    // Both serve at once: either may deliver the first range.
    assert!(
        [Some(author.account_id), Some(relay.account_id)].contains(&fetched.provider_account_id)
    );
    let export = tempfile::tempdir().unwrap();
    let destination = export.path().join("ranges.bin");
    with_timeout(fetcher.app.scoped_rooms().export_scoped_attachment(
        &fetcher.device,
        &fetcher.blobs,
        room_id,
        channel_id,
        reference.origin_operation_id,
        &destination,
    ))
    .await
    .unwrap();
    assert_eq!(std::fs::read(destination).unwrap(), bytes);
    let _ = relay_fetcher.stop().await;
    let _ = author_relay.stop().await;
    let _ = author_fetcher.stop().await;
    author.content_runtime.shutdown().await;
    with_timeout(author.server.shutdown()).await.unwrap();
    let _ = relay_sessions.shutdown().await;
    let _ = fetcher.sessions.shutdown().await;
    relay.content_runtime.shutdown().await;
    with_timeout(relay.server.shutdown()).await.unwrap();
    with_timeout(fetcher.endpoint.close()).await;
    with_timeout(author.mailbox_endpoint.close()).await;
    with_timeout(relay.mailbox_endpoint.close()).await;
}

/// ADR 0055 plan slice S23c2b. See this module's own doc for the full shape
/// and exactly what this does and does not cover. This whole file is
/// already gated `#[cfg(all(test, windows))]` at its own `mod` declaration
/// in `lib.rs` (matching `account_network_runtime::publication_tests`'s own
/// gate for the identical reason: everything in this file exists only for
/// these two real-network tests), so no further per-item `#[cfg(windows)]`
/// is needed here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn member_fetches_owner_attachment_over_real_iroh_then_delete_wins() {
    let base_ms = test_now_ms();

    let owner = with_timeout(spawn_real_iroh_owner(0xC3)).await;
    let member = with_timeout(spawn_real_iroh_member("s23c2b-member")).await;

    // ---- Owner authors a Space, a channel, its own writer lane, and one
    // message carrying one real attachment -- entirely locally, before any
    // network session exists.
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "S23c2b Space", base_ms)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", base_ms + 10)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, base_ms + 20)
        .unwrap();

    let source_dir = tempfile::tempdir().unwrap();
    let source_bytes: Vec<u8> = (0..9_000_u32).map(|index| (index % 251) as u8).collect();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "photo.bin",
        "application/octet-stream",
        &source_bytes,
    );
    let sent = with_timeout(owner.app.scoped_rooms().send_with_attachments(
        &owner.device,
        &owner.blobs,
        room_id,
        channel_id,
        "here is the file",
        vec![attachment],
        base_ms + 30,
    ))
    .await
    .expect("owner authors a message with one attachment");
    let owner_reference = message_attachment(
        &owner.app,
        &owner.device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .expect("owner's own local view already resolves its own attachment");
    let origin_operation_id = owner_reference.origin_operation_id;
    assert_eq!(owner_reference.state, ScopedAttachmentState::Available);

    // ---- Bootstrap genuine mutual membership entirely locally -- see this
    // module's own doc for why.
    let accept_op = bootstrap_mutual_membership(&owner, &member, room_id, base_ms);

    // Space membership alone grants no channel visibility -- the owner
    // must separately grant the member access to `channel_id` (ADR 0055
    // owner decision 20 also seals the channel's current epoch key to the
    // member's device in this same call, which covers the message already
    // sent above: the channel never rotated), or neither real sync nor
    // `messages()` would ever show the member anything in this channel.
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id,
                membership_operation_id: accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            base_ms + 60,
        )
        .unwrap();

    // ---- Establish the real scoped session -- see this module's own "Why
    // the owner dials the member" doc.
    let handshake_now_ms = base_ms + 1_000;
    let owner_handle =
        establish_real_scoped_session(&owner, &member, room_id, handshake_now_ms).await;

    // ---- Real anti-entropy sync delivers the channel, its writer lane,
    // the channel epoch key grant and the message -- proving genuine sync,
    // not a manual import, is what leaves the member in `NotDownloaded`.
    with_timeout(wait_for(|| {
        message_attachment(
            &member.app,
            &member.device,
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
        Arc::clone(&member.app),
        &member.endpoint,
        &member.blobs,
        &member.sessions,
        &member_fetch_guards,
        &member.device,
        room_id,
        channel_id,
        sent.operation_id,
        origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(
            &owner_reference,
        )),
    ))
    .await
    .expect("member fetches the attachment from the owner over real iroh");
    assert_eq!(outcome.provider_account_id, Some(owner.account_id));
    assert_eq!(outcome.content_id, owner_reference.content_id);
    assert_eq!(
        outcome.ciphertext_blob_hash,
        owner_reference.ciphertext_blob_hash
    );
    assert_eq!(outcome.ciphertext_bytes, owner_reference.ciphertext_bytes);

    let member_reference_after_fetch = message_attachment(
        &member.app,
        &member.device,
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
    let export_outcome = with_timeout(member.app.scoped_rooms().export_scoped_attachment(
        &member.device,
        &member.blobs,
        room_id,
        channel_id,
        origin_operation_id,
        &destination,
    ))
    .await
    .expect("member exports the fetched attachment");
    assert_eq!(export_outcome.file_bytes, source_bytes.len() as u64);
    assert_eq!(std::fs::read(&destination).unwrap(), source_bytes);

    downloads::check(
        &owner,
        &member,
        room_id,
        channel_id,
        sent.operation_id,
        &owner_reference,
        &source_bytes,
    )
    .await;

    // ---- Delete wins: once the owner tombstones the message (synced to
    // the member over the same still-live session), a fresh fetch attempt
    // for the identical reference -- even on this same member, which
    // already holds the bytes -- is refused, never silently treated as
    // "already available".
    owner
        .app
        .scoped_rooms()
        .delete_message(
            &owner.device,
            room_id,
            channel_id,
            sent.operation_id,
            base_ms + 2_000,
        )
        .unwrap();
    with_timeout(wait_for(|| {
        message_is_deleted(
            &member.app,
            &member.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
    }))
    .await;

    let second_attempt = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&member.app),
        &member.endpoint,
        &member.blobs,
        &member.sessions,
        &member_fetch_guards,
        &member.device,
        room_id,
        channel_id,
        sent.operation_id,
        origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(
            &owner_reference,
        )),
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
    let _ = member.sessions.shutdown().await;
    owner.content_runtime.shutdown().await;
    owner.server.shutdown().await.unwrap();
    with_timeout(member.endpoint.close()).await;
    with_timeout(owner.mailbox_endpoint.close()).await;
}

/// ADR 0055 plan slice S24b, owner decision 22, and test round 1, T9's end
/// to end trace of the Space image. See this module's own doc for the full
/// shape and exactly what this does and does not cover.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn member_fetches_owner_space_avatar_over_real_iroh_then_sees_it_cleared() {
    let base_ms = test_now_ms();

    let owner = with_timeout(spawn_real_iroh_owner(0xC4)).await;
    let member = with_timeout(spawn_real_iroh_member("s24b-member")).await;

    // ---- Owner authors a Space and sets a real PNG avatar -- entirely
    // locally, before any network session exists. No channel: the avatar
    // lives in `SPACE_GOVERNANCE` alone.
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "S24b Space", base_ms)
        .unwrap();
    let room_id = space.room_id;
    let source_bytes = avatar_png(0x5A);
    let avatar_operation_id = with_timeout(owner.app.scoped_rooms().set_space_avatar(
        &owner.device,
        &owner.blobs,
        room_id,
        source_bytes.clone(),
        owner.staging_dir.path(),
        base_ms + 30,
    ))
    .await
    .expect("owner sets a real PNG space avatar");

    // ---- Bootstrap genuine mutual membership entirely locally, then
    // establish the real scoped session -- see this module's own docs for
    // why. No channel access to grant: Space membership alone is enough to
    // see the avatar.
    bootstrap_mutual_membership(&owner, &member, room_id, base_ms);
    let handshake_now_ms = base_ms + 1_000;
    let owner_handle =
        establish_real_scoped_session(&owner, &member, room_id, handshake_now_ms).await;

    // ---- Real anti-entropy sync delivers the `SPACE_AVATAR_SET` operation
    // -- proving genuine sync, not a manual import, is what leaves the
    // member's own avatar reference not yet available.
    with_timeout(wait_for(|| {
        member
            .app
            .scoped_rooms()
            .current_space_avatar_reference(room_id)
            .ok()
            .flatten()
            .is_some_and(|reference| {
                reference.avatar_operation_id == avatar_operation_id && !reference.available
            })
    }))
    .await;
    let spaces = member.app.scoped_rooms().list_spaces().unwrap();
    let summary = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .expect("member's own space list already shows the synced space");
    let avatar_summary = summary
        .avatar
        .as_ref()
        .expect("member's own projection already shows the synced avatar");
    assert!(!avatar_summary.available, "{avatar_summary:?}");

    // ---- The fetch use case itself, driven directly through its own free
    // function -- see this module's own doc for why.
    let member_fetch_guards = ScopedAttachmentFetchGuards::default();
    let outcome = with_timeout(fetch_scoped_space_avatar_ciphertext(
        Arc::clone(&member.app),
        &member.endpoint,
        &member.blobs,
        &member.sessions,
        &member_fetch_guards,
        room_id,
    ))
    .await
    .expect("member fetches the space avatar from the owner over real iroh");
    assert_eq!(outcome.avatar_operation_id, avatar_operation_id);
    assert_eq!(outcome.provider_account_id, Some(owner.account_id));

    // ---- The member's own `space_avatar_image` decrypts and verifies the
    // owner's exact source bytes.
    let image = with_timeout(
        member
            .app
            .scoped_rooms()
            .space_avatar_image(&member.blobs, room_id),
    )
    .await
    .expect("member reads the fetched space avatar")
    .expect("member's space now has a current avatar");
    assert_eq!(image.encoded, source_bytes);
    assert_eq!(image.media_type, "image/png");
    assert_eq!(image.pixel_width, 2);
    assert_eq!(image.pixel_height, 3);
    let member_summary_avatar = |app: &Arc<HubApp>| {
        app.scoped_rooms()
            .list_spaces()
            .unwrap()
            .into_iter()
            .find(|summary| summary.room_id == room_id)
            .expect("the member's space list shows the space")
            .avatar
    };
    assert!(
        member_summary_avatar(&member.app).is_some_and(|avatar| avatar.available),
        "the fetched avatar shows as available"
    );

    // ---- Test round 1, T9: the owner clears the avatar; the same live
    // session brings the member a Space with no avatar at all.
    owner
        .app
        .scoped_rooms()
        .clear_space_avatar(&owner.device, room_id, base_ms + 2_000)
        .expect("owner clears the space avatar");
    with_timeout(wait_for(|| {
        member
            .app
            .scoped_rooms()
            .current_space_avatar_reference(room_id)
            .is_ok_and(|reference| reference.is_none())
    }))
    .await;
    let cleared = with_timeout(
        member
            .app
            .scoped_rooms()
            .space_avatar_image(&member.blobs, room_id),
    )
    .await
    .expect("member reads the cleared space avatar");
    assert_eq!(cleared, None);
    assert_eq!(member_summary_avatar(&member.app), None);

    // ---- Cleanup.
    let _ = owner_handle.stop().await;
    let _ = member.sessions.shutdown().await;
    owner.content_runtime.shutdown().await;
    owner.server.shutdown().await.unwrap();
    with_timeout(member.endpoint.close()).await;
    with_timeout(owner.mailbox_endpoint.close()).await;
}

/// ADR 0055 plan slice S27, owner decision 24: "targeted dial for fetches".
/// A bounded device may hold no session at all with the exact member
/// holding an attachment's ciphertext -- here, `fetcher` starts connected
/// only to `relay`, a fellow Space/channel member that has never downloaded
/// the attachment itself (so its own permit request legitimately refuses,
/// most likely `NOT_CUSTODIED`), never to `owner`, the attachment's own
/// author. The fetch still succeeds: `fetch_with_targeted_retry` (this
/// crate's own `scoped_attachment_fetch` module) resolves the attachment's
/// author from the referencing message's already-known one (see
/// `resolve_not_downloaded_reference`'s own doc for why that stands in for
/// the origin operation's own author here), asks
/// `ScopedRoomSessionRuntime::ensure_session_with` to dial `owner` directly
/// -- outside the ordinary fan-out target and ignoring any retry cooldown --
/// and asks again once that session is live.
///
/// The owner runs its own runtime on its server's scoped-ALPN channel
/// ([`spawn_owner_scoped_runtime`]), as production does, so that dial is
/// actually answered: without one, the server queues the link unread and
/// the dialer's handshake waits out its 20 s establishment deadline. Every
/// runtime here is accept-only ([`accept_only_fanout`]): otherwise the
/// fetcher's own 1 s reconcile tick would redial the owner it just had a
/// warm-up session with (recently-sessioned members come first), and the
/// sanity check below could not tell that dial from the targeted one. So
/// `owner`<->`fetcher` is never established any other way in this test,
/// and the fetch succeeding at all already proves the targeted dial ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn member_fetches_owner_attachment_through_a_targeted_dial_when_no_connected_peer_holds_it() {
    let base_ms = test_now_ms();

    let owner = with_timeout(spawn_real_iroh_owner(0xC5)).await;
    let owner_sessions = spawn_owner_scoped_runtime(&owner, accept_only_fanout());
    let relay = with_timeout(spawn_real_iroh_member_with_fanout(
        "s27-relay",
        accept_only_fanout(),
    ))
    .await;
    let fetcher = with_timeout(spawn_real_iroh_member_with_fanout(
        "s27-fetcher",
        accept_only_fanout(),
    ))
    .await;

    // ---- Owner authors a Space, a channel, its own writer lane, and one
    // message carrying one real attachment -- entirely locally, before any
    // network session exists.
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "S27 Space", base_ms)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", base_ms + 10)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, base_ms + 20)
        .unwrap();

    let source_dir = tempfile::tempdir().unwrap();
    let source_bytes: Vec<u8> = (0..4_000_u32).map(|index| (index % 251) as u8).collect();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "relay.bin",
        "application/octet-stream",
        &source_bytes,
    );
    let sent = with_timeout(owner.app.scoped_rooms().send_with_attachments(
        &owner.device,
        &owner.blobs,
        room_id,
        channel_id,
        "fetch me through a targeted dial",
        vec![attachment],
        base_ms + 30,
    ))
    .await
    .expect("owner authors a message with one attachment");
    let owner_reference = message_attachment(
        &owner.app,
        &owner.device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .expect("owner's own local view already resolves its own attachment");
    let origin_operation_id = owner_reference.origin_operation_id;
    assert_eq!(owner_reference.state, ScopedAttachmentState::Available);

    // ---- Bootstrap genuine mutual membership -- owner with each of relay
    // and fetcher, and relay with fetcher too (so fetcher's own local state
    // already knows relay as a fellow member and can dial it directly).
    let relay_accept_op = bootstrap_mutual_membership(&owner, &relay, room_id, base_ms);
    // Before fetcher joins: the Space scope fetcher imports while joining
    // already holds relay's acceptance, which it can only admit knowing
    // relay's authority.
    relay.app.scoped_rooms().register_account_authority(
        fetcher
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    fetcher.app.scoped_rooms().register_account_authority(
        relay
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let fetcher_accept_op = bootstrap_mutual_membership(&owner, &fetcher, room_id, base_ms + 200);

    // Both relay and fetcher get real channel access -- relay so its own
    // permit refusal is a genuine `NOT_CUSTODIED` (it sees the channel, it
    // simply never fetched the bytes), fetcher so it can resolve and fetch
    // the reference at all.
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: relay.account_id,
                membership_operation_id: relay_accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            base_ms + 260,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: fetcher.account_id,
                membership_operation_id: fetcher_accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            base_ms + 270,
        )
        .unwrap();

    // ---- Warm fetcher's own iroh endpoint-level path knowledge for
    // owner's remote id, then tear the session back down. `EndpointMode::LocalOnly`
    // has no discovery service at all (see `scoped_attachment_fetch`'s own
    // "Addressing, and what iroh actually does with a bare endpoint id"
    // doc), so a *cold* bare-id dial -- no prior connection to that remote
    // id at all -- cannot resolve an address; every real-iroh test in this
    // crate sidesteps that for a *first* connection by dialing an address
    // obtained in-process rather than through `ScopedRoomSessionRuntime`'s
    // own bare-id reconciliation. `ensure_session_with`'s own later dial has
    // no such in-process address to use -- it only ever has whatever
    // `peer_active_endpoint_ids` resolves, a bare id -- so this establishes
    // one real connection first (owner dials fetcher directly, trivial:
    // owner already holds fetcher's real address in-process, exactly
    // `establish_real_scoped_session`'s own designed use), which leaves
    // iroh's own per-remote path state for owner's id non-empty from
    // fetcher's side too (that state is `Endpoint`-level, keyed by remote
    // id and shared across every ALPN and every connection to that id --
    // the identical property the Blob GET's own bare-id dial already relies
    // on once a scoped session exists), then stops it immediately so this
    // test's own observable state (`fetcher.sessions.connected_peers`)
    // starts clean, with no session to owner at all, once the stop is
    // actually reaped.
    let warm_up_handle =
        establish_real_scoped_session(&owner, &fetcher, room_id, base_ms + 800).await;
    let _ = warm_up_handle.stop().await;
    let warm_up_reaped_deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if !fetcher
            .sessions
            .connected_peers(room_id)
            .await
            .contains(&owner.account_id)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < warm_up_reaped_deadline,
            "fetcher's own warm-up session with owner never got reaped"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // ---- Establish owner<->relay and relay<->fetcher over real iroh --
    // never owner<->fetcher: that link (beyond the warm-up above, already
    // torn back down) is exactly what this test proves gets created on
    // demand.
    let owner_handle =
        establish_real_scoped_session(&owner, &relay, room_id, base_ms + 1_000).await;
    let relay_handle =
        establish_real_scoped_session_between_members(&relay, &fetcher, room_id, base_ms + 1_100)
            .await;

    // ---- Real anti-entropy sync delivers the channel, its writer lane, the
    // channel epoch key grant and the message to both relay and fetcher --
    // relay so it can legitimately be asked (and refuse), fetcher so it can
    // resolve the reference to fetch at all.
    with_timeout(wait_for(|| {
        message_attachment(
            &relay.app,
            &relay.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .is_some_and(|reference| reference.state == ScopedAttachmentState::NotDownloaded)
    }))
    .await;
    with_timeout(wait_for(|| {
        message_attachment(
            &fetcher.app,
            &fetcher.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .is_some_and(|reference| reference.state == ScopedAttachmentState::NotDownloaded)
    }))
    .await;

    // ---- Sanity: fetcher starts connected only to relay, never to owner --
    // proving whatever follows cannot be explained by an ordinary
    // already-connected fetch.
    assert!(
        fetcher
            .sessions
            .connected_peers(room_id)
            .await
            .contains(&relay.account_id),
        "fetcher must already be connected to relay"
    );
    assert!(
        !fetcher
            .sessions
            .connected_peers(room_id)
            .await
            .contains(&owner.account_id),
        "fetcher must not already be connected to owner"
    );

    // ---- The fetch itself: fetcher tries relay first (refused -- relay
    // never downloaded this attachment), then this crate's own
    // targeted-dial fallback ensures a session with owner (the message's
    // own author) and asks again.
    let fetcher_fetch_guards = ScopedAttachmentFetchGuards::default();
    let outcome = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&fetcher.app),
        &fetcher.endpoint,
        &fetcher.blobs,
        &fetcher.sessions,
        &fetcher_fetch_guards,
        &fetcher.device,
        room_id,
        channel_id,
        sent.operation_id,
        origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(
            &owner_reference,
        )),
    ))
    .await
    .expect("fetcher fetches the attachment from owner through a targeted dial");
    assert_eq!(outcome.provider_account_id, Some(owner.account_id));
    assert_eq!(outcome.content_id, owner_reference.content_id);
    assert_eq!(
        outcome.ciphertext_blob_hash,
        owner_reference.ciphertext_blob_hash
    );
    assert_eq!(outcome.ciphertext_bytes, owner_reference.ciphertext_bytes);

    // ---- fetcher now also holds a session with owner -- the targeted
    // dial's own effect, still live afterward.
    assert!(
        fetcher
            .sessions
            .connected_peers(room_id)
            .await
            .contains(&owner.account_id),
        "fetcher must now hold a session with owner, installed by the targeted dial"
    );

    let fetcher_reference_after_fetch = message_attachment(
        &fetcher.app,
        &fetcher.device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .expect("fetcher still resolves its own attachment reference");
    assert_eq!(
        fetcher_reference_after_fetch.state,
        ScopedAttachmentState::Available
    );

    // ---- Cleanup.
    let _ = owner_handle.stop().await;
    let _ = relay_handle.stop().await;
    let _ = owner_sessions.shutdown().await;
    let _ = relay.sessions.shutdown().await;
    let _ = fetcher.sessions.shutdown().await;
    owner.content_runtime.shutdown().await;
    owner.server.shutdown().await.unwrap();
    with_timeout(relay.endpoint.close()).await;
    with_timeout(fetcher.endpoint.close()).await;
    with_timeout(owner.mailbox_endpoint.close()).await;
}

/// A provider that takes a fetch's connection and GET and never answers.
#[derive(Debug)]
struct NeverSends;

impl iroh::protocol::ProtocolHandler for NeverSends {
    async fn accept(
        &self,
        _connection: iroh::endpoint::Connection,
    ) -> Result<(), iroh::protocol::AcceptError> {
        std::future::pending().await
    }
}

/// Bot swarm bug 6, end to end over real iroh: a device whose own fetch is
/// stalled on a peer that never sends -- holding its store's share for as
/// long as that fetch's idle deadline -- while another of its fetches
/// persists under the blob barrier, still serves a member's GET promptly.
/// Before the fix the persist's store write queued behind the stalled
/// fetch, holding the barrier, and the provider loop waited on that barrier
/// inline, so the member's fetch failed and nothing on the device was served
/// until the stalled fetch was dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_owner_serves_a_member_while_its_own_fetch_stalls_on_a_silent_peer() {
    let base_ms = test_now_ms();

    let owner = with_timeout(spawn_real_iroh_owner(0xB6)).await;
    let member = with_timeout(spawn_real_iroh_member("bug6-member")).await;
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Bug 6 Space", base_ms)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", base_ms + 10)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, base_ms + 20)
        .unwrap();
    let source_dir = tempfile::tempdir().unwrap();
    let source_bytes: Vec<u8> = (0..9_000_u32).map(|index| (index % 241) as u8).collect();
    let attachment = outgoing_attachment(
        source_dir.path(),
        "served.bin",
        "application/octet-stream",
        &source_bytes,
    );
    let sent = with_timeout(owner.app.scoped_rooms().send_with_attachments(
        &owner.device,
        &owner.blobs,
        room_id,
        channel_id,
        "a file to serve",
        vec![attachment],
        base_ms + 30,
    ))
    .await
    .expect("owner authors a message with one attachment");
    let owner_reference = message_attachment(
        &owner.app,
        &owner.device,
        room_id,
        channel_id,
        sent.operation_id,
    )
    .expect("owner resolves its own attachment");
    let accept_op = bootstrap_mutual_membership(&owner, &member, room_id, base_ms);
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id,
                membership_operation_id: accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            base_ms + 60,
        )
        .unwrap();
    let owner_handle =
        establish_real_scoped_session(&owner, &member, room_id, base_ms + 1_000).await;
    with_timeout(wait_for(|| {
        message_attachment(
            &member.app,
            &member.device,
            room_id,
            channel_id,
            sent.operation_id,
        )
        .is_some_and(|reference| reference.state == ScopedAttachmentState::NotDownloaded)
    }))
    .await;

    // ---- The owner's own fetch stalls on a peer that never sends.
    let silent = with_timeout(
        EndpointConfig::new(SecretKey::from_bytes(&[0xB7; 32]), EndpointMode::LocalOnly).bind(),
    )
    .await
    .expect("bind the silent provider");
    let silent = iroh::protocol::Router::builder(silent)
        .accept(iroh_blobs::ALPN, NeverSends)
        .spawn();
    let connection = with_timeout(hub_net::connect_alpn(
        owner.server.endpoint(),
        silent.endpoint().addr(),
        iroh_blobs::ALPN,
    ))
    .await
    .expect("the owner reaches the silent provider");
    let hub_net::SpaceBlobFetchPreparation::Remote(prepared) =
        with_timeout(owner.blobs.prepare_space_blob_fetch(
            hub_core::ids::CiphertextBlobHash::from_bytes([0xB8; 32]),
            64 * 1_024,
        ))
        .await
        .unwrap()
    else {
        panic!("a blob the owner never held is fetched");
    };
    let stalled_store = owner.blobs.clone();
    let stalled = tokio::spawn(async move {
        stalled_store
            .execute_space_blob_fetch(connection, prepared)
            .await
    });
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(!stalled.is_finished(), "the silent provider never answers");

    // ---- Meanwhile another fetch of the owner's persists, under the blob
    // barrier as a DM file's fetch does.
    let fetched_path = write_source_file(source_dir.path(), "fetched.bin", &[0xB9; 4_096]);
    let fetched = with_timeout(owner.blobs.import_pinned_ciphertext(
        &fetched_path,
        hub_core::ids::ContentId::from_bytes([0xBA; 32]),
    ))
    .await
    .unwrap();
    let hub_net::SpaceBlobFetchPreparation::Local(verified) = with_timeout(
        owner
            .blobs
            .prepare_space_blob_fetch(fetched.hash, fetched.ciphertext_size),
    )
    .await
    .unwrap() else {
        panic!("an imported blob is complete locally");
    };
    let persist_app = Arc::clone(&owner.app);
    let persist_store = owner.blobs.clone();
    let persist = tokio::spawn(async move {
        let _barrier = persist_app.acquire_physical_blob_operation().await;
        persist_store
            .install_verified_content_pin(
                &verified,
                hub_core::ids::ContentId::from_bytes([0xBB; 32]),
            )
            .await
    });

    // ---- The member's GET is served promptly all the same.
    let started = std::time::Instant::now();
    let member_fetch_guards = ScopedAttachmentFetchGuards::default();
    let outcome = tokio::time::timeout(
        Duration::from_secs(20),
        fetch_scoped_attachment_ciphertext(
            Arc::clone(&member.app),
            &member.endpoint,
            &member.blobs,
            &member.sessions,
            &member_fetch_guards,
            &member.device,
            room_id,
            channel_id,
            sent.operation_id,
            owner_reference.origin_operation_id,
            &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(
                &owner_reference,
            )),
        ),
    )
    .await
    .expect("the member's fetch must not wait for the owner's stalled fetch")
    .expect("the owner serves the member while its own fetch stalls");
    assert_eq!(outcome.provider_account_id, Some(owner.account_id));
    assert!(
        started.elapsed() < hub_net::SPACE_BLOB_GET_IDLE_TIMEOUT,
        "served in {:?}, before the stalled fetch could end",
        started.elapsed()
    );
    assert!(
        with_timeout(persist)
            .await
            .unwrap()
            .expect("the persist completes while the fetch stalls")
    );
    assert!(!stalled.is_finished(), "the owner's fetch is still stalled");
    let export_dir = tempfile::tempdir().unwrap();
    let destination = export_dir.path().join("served.bin");
    with_timeout(member.app.scoped_rooms().export_scoped_attachment(
        &member.device,
        &member.blobs,
        room_id,
        channel_id,
        owner_reference.origin_operation_id,
        &destination,
    ))
    .await
    .expect("the member exports the served attachment");
    assert_eq!(std::fs::read(&destination).unwrap(), source_bytes);

    // ---- Cleanup.
    stalled.abort();
    let _ = stalled.await;
    let _ = owner_handle.stop().await;
    let _ = member.sessions.shutdown().await;
    owner.content_runtime.shutdown().await;
    owner.server.shutdown().await.unwrap();
    let _ = silent.shutdown().await;
    with_timeout(member.endpoint.close()).await;
    with_timeout(owner.mailbox_endpoint.close()).await;
}

/// A member that rendered a received Space sticker keeps its ciphertext and
/// serves it to a later member after the sticker's author goes offline.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_who_rendered_a_sticker_still_serves_it_after_its_author_goes_offline() {
    let author = with_timeout(spawn_real_iroh_owner(0xA7)).await;
    let relay = with_timeout(spawn_real_iroh_owner(0xA8)).await;
    let fetcher = with_timeout(spawn_real_iroh_member_with_fanout(
        "sticker-reseed-c",
        accept_only_fanout(),
    ))
    .await;
    let relay_sessions = spawn_owner_scoped_runtime(&relay, accept_only_fanout());
    let base_ms = test_now_ms().saturating_sub(1_000);
    let room_id = author
        .app
        .scoped_rooms()
        .create_space(&author.device, "Sticker reseed", base_ms)
        .unwrap()
        .room_id;
    let channel_id = author
        .app
        .scoped_rooms()
        .create_channel(&author.device, room_id, "stickers", base_ms + 10)
        .unwrap();
    let relay_join = bootstrap_member_account(
        &author,
        &relay.app,
        &relay.device,
        relay.account_id,
        room_id,
        base_ms + 20,
    );
    relay.app.scoped_rooms().register_account_authority(
        fetcher
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    fetcher.app.scoped_rooms().register_account_authority(
        relay
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let fetcher_join = bootstrap_mutual_membership(&author, &fetcher, room_id, base_ms + 100);
    for (account_id, membership_operation_id, now_ms) in [
        (
            relay.account_id,
            relay_join.unsigned.operation_id,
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
    let sticker = crate::import_sticker(&STICKER_PNG, "wave").unwrap();
    let marker = hub_core::sticker::StickerMarker {
        title: sticker.title.clone(),
        width: sticker.width,
        height: sticker.height,
        sticker_id: sticker.sticker_id,
        pack_item: None,
        ext: Default::default(),
    };
    let sent = with_timeout(author.app.scoped_rooms().send_sticker(
        &author.device,
        &author.blobs,
        room_id,
        channel_id,
        sticker.bytes.clone(),
        marker,
        None,
        None,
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
    let dialer = IrohScopedDialer::new(author.server.endpoint().clone());
    let link = with_timeout(dialer.dial(relay.server.endpoint().addr(), ALPN_ROOM_SCOPED_SESSION))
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
    let author_relay = with_timeout(establish_and_join_scoped_session(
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
        &relay_sessions,
        room_id,
        author.account_id,
    ))
    .await;
    let author_fetcher =
        establish_real_scoped_session(&author, &fetcher, room_id, test_now_ms()).await;
    with_timeout(wait_for(|| {
        [&relay.app, &fetcher.app]
            .into_iter()
            .zip([&relay.device, &fetcher.device])
            .all(|(app, device)| {
                message_attachment(app, device, room_id, channel_id, sent.operation_id).is_some_and(
                    |reference| reference.state == ScopedAttachmentState::NotDownloaded,
                )
            })
    }))
    .await;
    let relay_guards = ScopedAttachmentFetchGuards::default();
    let downloaded = with_timeout(fetch_scoped_attachment_ciphertext(
        Arc::clone(&relay.app),
        relay.server.endpoint(),
        &relay.blobs,
        &relay_sessions,
        &relay_guards,
        &relay.device,
        room_id,
        channel_id,
        sent.operation_id,
        reference.origin_operation_id,
        &crate::AttachmentFetchIntent::manual(crate::AttachmentFetchMetadata::from(&reference)),
    ))
    .await
    .expect("the relay fetches the author's sticker ciphertext");
    assert_eq!(downloaded.provider_account_id, Some(author.account_id));
    with_timeout(relay.app.scoped_rooms().sticker_message_bytes(
        &relay.device,
        &relay.blobs,
        room_id,
        channel_id,
        sent.operation_id,
    ))
    .await
    .expect("the relay renders the sticker");
    let owners = relay
        .app
        .store()
        .physical_blobs()
        .owners(
            hub_store::PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes()),
            hub_store::MAX_PHYSICAL_BLOB_OWNERS,
        )
        .unwrap();
    assert!(
        owners.iter().any(|owner| matches!(owner.kind, hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy(id) if id == reference.content_id)),
        "rendering the sticker keeps the relay's copy to serve"
    );
    let current = relay.app.store().content_resource_policy().get().unwrap();
    let mut policy = current.policy;
    policy.enabled = true;
    policy.paused = false;
    crate::replace_content_resource_policy(&relay.app, current.revision, policy).unwrap();
    let relay_fetcher =
        establish_real_scoped_session(&relay, &fetcher, room_id, test_now_ms()).await;
    let author_endpoint = author.server.endpoint().clone();
    let _ = author_relay.stop().await;
    let _ = author_fetcher.stop().await;
    author.content_runtime.shutdown().await;
    with_timeout(author.server.shutdown()).await.unwrap();
    with_timeout(author_endpoint.close()).await;
    let deadline = tokio::time::Instant::now() + OPERATION_TIMEOUT;
    loop {
        let peers = fetcher.sessions.connected_peers(room_id).await;
        if peers == vec![relay.account_id] {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the later member must retain only its live session to the relay, got {peers:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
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
    .expect("the later member fetches the relay's sticker copy while the author is offline");
    assert_eq!(fetched.provider_account_id, Some(relay.account_id));
    let _ = relay_fetcher.stop().await;
    let _ = relay_sessions.shutdown().await;
    let _ = fetcher.sessions.shutdown().await;
    relay.content_runtime.shutdown().await;
    with_timeout(relay.server.shutdown()).await.unwrap();
    with_timeout(fetcher.endpoint.close()).await;
    with_timeout(author.mailbox_endpoint.close()).await;
    with_timeout(relay.mailbox_endpoint.close()).await;
}
