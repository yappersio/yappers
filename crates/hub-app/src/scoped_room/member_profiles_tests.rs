//! In-process tests for plan slice S47b: member display names
//! (`super::member_profiles`) over real sessions on
//! `hub_net::scoped_link::MemoryNetwork` with a paused clock, which also
//! moves the presence clock the cards are issued at. [`fresh_join`] runs the
//! real join exchange for a joiner that holds nothing of the Space; a
//! member's side of its session with the owner is otherwise driven by hand
//! ([`ManualPeer`]), so a test writes cards of its own -- forged, foreign or
//! stale -- and sees every frame the owner's session sends back.
//!
//! `TestAccount`, `endpoint_id_from_seed`, `dial_pair`, `invite_and_join`,
//! `space_with_members`, `handshake_with_owner`, `ManualPeer`, `eventually`,
//! `settle`, `space_inviting` and `fresh_join` are trimmed copies of
//! `space_presence_tests.rs`'s own helpers, per the convention of copying
//! rather than sharing across sibling test modules.

use std::{sync::Arc, time::Duration};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domain::{ProfileDisplayName, ProfileSmallAvatar},
    friend_invite::FriendInvite,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{
        AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId, RoomId, RoomOperationId,
        RoomScopeId,
    },
    manifest::{DirectAddresses, RelayUrls},
    message::MessageType,
    room_member_profile_card::{RoomMemberProfileCard, RoomMemberProfileCardUnsigned},
    room_scope::derive_room_scope_id,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedMemberProfileCards, RoomScopedWantOpsList,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener, ScopedSendStream,
    read_frame_generic, short_code_registry::MemoryShortCodeRegistry, write_frame_generic,
};
use hub_store::LocalIdentity;
use tokio::sync::mpsc;

use crate::{HubApp, InitialVaultProtector, ProfileAvatarUpdate, ProfileUpdate};

use super::{
    EstablishedScopedSession, ScopedInviteTicket, authoring, gossip, join, member_profiles,
    scoped_session_accept, scoped_session_initiate, sync, voice_presence,
};

/// Bound on waiting for what the live path delivers.
const LIVE_BOUND: Duration = Duration::from_secs(10);

/// Bound on a hand-driven member reading one frame: longer than any test
/// here runs.
const FRAME_BOUND: Duration = Duration::from_secs(900);

/// One locally created account plus its data directory, closed over its own
/// `HubApp`, with an owned `Arc<DeviceKeyBundle>` moved out of its vault
/// session by binding one throwaway `LocalOnly` endpoint.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
}

impl TestAccount {
    /// An account whose profile shows `name`.
    async fn create(password: &str, name: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        let node = unlocked
            .bind(EndpointMode::LocalOnly)
            .await
            .expect("bind a throwaway endpoint for its device key bundle");
        let device = node.shared_signing_device();
        let account = Self {
            _dir: dir,
            app,
            identity,
            device,
        };
        account.rename(name, 500);
        account
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    /// Sets this account's profile name.
    fn rename(&self, name: &str, at_ms: u64) {
        self.set_profile(name, ProfileAvatarUpdate::Keep, at_ms);
    }

    /// Sets this account's profile name and does `avatar` to its photo.
    fn set_profile(&self, name: &str, avatar: ProfileAvatarUpdate, at_ms: u64) {
        self.app
            .profile_authoring()
            .set(
                &self.device,
                ProfileUpdate {
                    display_name: ProfileDisplayName::new(name.to_owned()).expect("a name"),
                    about: None,
                    status: None,
                    avatar,
                    banner: crate::ProfileBannerUpdate::Keep,
                },
                at_ms,
            )
            .expect("set the profile");
    }

    /// The profile revision this account's view holds now; a session's
    /// handshake leaves the stored view stale, so it is rebuilt first.
    fn profile_revision(&self) -> u64 {
        self.app
            .rebuild_account_view(self.account_id())
            .expect("rebuild the account view")
            .snapshot
            .id_body
            .profile
            .expect("the account has a profile")
            .revision
    }
}

/// Derives a valid Iroh endpoint identity from a byte seed, along with the
/// raw `hub-core` identity `MemoryNetwork` keys endpoints by.
fn endpoint_id_from_seed(seed: u8) -> (iroh::EndpointId, hub_core::ids::IrohEndpointId) {
    let secret = iroh::SecretKey::from_bytes(&[seed; 32]);
    let public = secret.public();
    let core_id = hub_core::ids::IrohEndpointId::from_bytes(*public.as_bytes());
    (public, core_id)
}

/// One connected pair of `ScopedLink`s over `network`: the dialer's own link
/// and the link the listener accepted.
async fn dial_pair(
    network: &MemoryNetwork,
    dialer_seed: u8,
    listener_seed: u8,
) -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let (listener_public, listener_id) = endpoint_id_from_seed(listener_seed);
    let (_dialer_public, dialer_id) = endpoint_id_from_seed(dialer_seed);
    let listener = network.listen(listener_id, ROOM_SCOPED_SESSION_ALPN);
    let dialer = network.dialer(dialer_id);
    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(
            iroh::EndpointAddr::new(listener_public),
            ROOM_SCOPED_SESSION_ALPN
        ),
        listener.accept()
    );
    (
        dial_result.expect("dial scoped link"),
        accept_result.expect("accept scoped link"),
    )
}

/// Invites `member` into `owner`'s Space and admits its acceptance into
/// `owner`'s store, `member` importing the Space's history first.
fn invite_and_join(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    base_ms: u64,
) -> RoomOperationId {
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, member.account_id(), base_ms + 10)
        .expect("invite member");
    let space_ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read owner's space scope operations");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(&member.device, &ticket, base_ms + 20)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(&member.device, &ticket, request, base_ms + 30)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));
    accept_op.unsigned.operation_id
}

/// One Space `owner` creates, every account of `members` invited and
/// admitted in `owner`'s store, each pair holding the other's authority.
fn space_with_members(owner: &TestAccount, members: &[&TestAccount], base_ms: u64) -> RoomId {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() == b.account_id() {
                continue;
            }
            a.app.scoped_rooms().register_account_authority(
                b.app
                    .scoped_rooms()
                    .local_account_authority(room_id)
                    .expect("peer local authority"),
            );
        }
    }
    let mut step_ms = base_ms + 100;
    for member in members {
        invite_and_join(owner, member, room_id, step_ms);
        step_ms += 100;
    }
    room_id
}

/// Completes a real handshake between `member`, dialing, and `owner` over a
/// fresh link pair, and starts `owner`'s sync loop. Returns `member`'s link
/// and `owner`'s session handle.
async fn handshake_with_owner(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
    seeds: (u8, u8),
) -> (Arc<dyn ScopedLink>, sync::ScopedSyncHandle) {
    let (member_link, owner_link) = dial_pair(network, seeds.0, seeds.1).await;
    let (initiated, accepted): (Result<EstablishedScopedSession, _>, _) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            member_link.clone(),
            room_id,
            &member.device,
            2_000
        ),
        scoped_session_accept(&owner.app, owner_link.clone(), &owner.device, 2_000),
    );
    initiated.expect("the member initiates");
    let owner_session = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        owner_link,
        accepted.expect("the owner accepts"),
        Arc::clone(&owner.device),
    );
    (member_link, owner_session)
}

/// A member's side of a session with the owner, driven by hand (see the
/// module doc): every frame the owner sends arrives on `frames`.
struct ManualPeer {
    _link: Arc<dyn ScopedLink>,
    send: ScopedSendStream,
    frames: mpsc::UnboundedReceiver<RoomScopedFrameKind>,
    owner_session: sync::ScopedSyncHandle,
}

impl ManualPeer {
    async fn connect(
        network: &MemoryNetwork,
        member: &TestAccount,
        owner: &TestAccount,
        room_id: RoomId,
        seeds: (u8, u8),
    ) -> Self {
        let (link, owner_session) =
            handshake_with_owner(network, member, owner, room_id, seeds).await;
        let (send, mut recv) = link.open_bi().await.expect("open the sync stream");
        let (frames_tx, frames) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let read = read_frame_generic(&mut recv, &[MessageType::RoomScoped], FRAME_BOUND);
                let Ok(frame) = read.await else {
                    return;
                };
                let Ok(frame) = decode_canonical_body::<RoomScopedFrame>(frame.body()) else {
                    return;
                };
                if frames_tx.send(frame.kind).is_err() {
                    return;
                }
            }
        });
        Self {
            _link: link,
            send,
            frames,
            owner_session,
        }
    }

    /// Writes one frame to the owner; the first one starts its session.
    async fn write(&mut self, kind: RoomScopedFrameKind) {
        assert!(self.try_write(kind).await, "write a frame");
    }

    /// Writes one frame to the owner, whose session may have ended; whether
    /// it was written.
    async fn try_write(&mut self, kind: RoomScopedFrameKind) -> bool {
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind,
        };
        let body = encode_canonical_body(&frame).expect("encode a frame");
        write_frame_generic(&mut self.send, MessageType::RoomScoped, &body, LIVE_BOUND)
            .await
            .is_ok()
    }

    /// What `wanted` picks from the next frame the owner sends that it picks
    /// anything from, skipping the others; `None` when no such frame arrives
    /// within `within` of virtual time, or the owner's session ended.
    async fn next_frame<T>(
        &mut self,
        within: Duration,
        mut wanted: impl FnMut(&RoomScopedFrameKind) -> Option<T>,
    ) -> Option<T> {
        let frames = &mut self.frames;
        tokio::time::timeout(within, async move {
            loop {
                let kind = frames.recv().await?;
                if let Some(found) = wanted(&kind) {
                    return Some(found);
                }
            }
        })
        .await
        .ok()
        .flatten()
    }

    /// Writes `kind` as the first frame, and waits until the owner's session
    /// has started, which its opening heads round shows.
    async fn start(&mut self, kind: RoomScopedFrameKind) {
        self.write(kind).await;
        let started = self
            .next_frame(LIVE_BOUND, |kind| {
                matches!(kind, RoomScopedFrameKind::Heads { .. }).then_some(())
            })
            .await;
        assert!(started.is_some(), "the owner's session never started");
    }

    async fn stop(self) {
        let _ = self.owner_session.stop().await;
    }
}

/// Waits until `done` holds, checking every 10 ms of virtual time for at most
/// `within`. `false` when the bound passes first.
async fn eventually(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if done() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Cooperatively yields long enough for already-queued, non-timer work to
/// settle, without advancing the clock.
async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

/// The topic a Space's cards travel on: its governance scope's id.
fn space_topic(room_id: RoomId) -> RoomScopeId {
    derive_room_scope_id(&authoring::space_scope(room_id)).expect("derive the Space's topic")
}

/// A Space `owner` creates, and its invite of `joiner`, which imports
/// nothing of it.
fn space_inviting(owner: &TestAccount, joiner: &TestAccount) -> (RoomId, ScopedInviteTicket) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let ticket = rooms
        .invite(&owner.device, room_id, joiner.account_id(), 1_100)
        .expect("invite the joiner");
    (room_id, ticket)
}

/// `joiner`, holding nothing of `room_id` but `ticket`, runs a real
/// handshake and join exchange with `owner` over a fresh link pair. Returns
/// the owner's session handle, then the joiner's.
async fn fresh_join(
    network: &MemoryNetwork,
    owner: &TestAccount,
    joiner: &TestAccount,
    room_id: RoomId,
    ticket: &ScopedInviteTicket,
    seeds: (u8, u8),
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
    let (joiner_link, owner_link) = dial_pair(network, seeds.0, seeds.1).await;
    let (initiated, accepted) = tokio::join!(
        scoped_session_initiate(
            &joiner.app,
            joiner_link.clone(),
            room_id,
            &joiner.device,
            2_000
        ),
        scoped_session_accept(&owner.app, owner_link.clone(), &owner.device, 2_000),
    );
    let (joined, admitted) = tokio::join!(
        join::establish_and_join_scoped_session(
            Arc::clone(&joiner.app),
            joiner_link,
            initiated.expect("the joiner initiates"),
            Arc::clone(&joiner.device),
            Some(ticket),
            2_100,
        ),
        join::establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            owner_link,
            accepted.expect("the owner accepts"),
            Arc::clone(&owner.device),
            None,
            2_100,
        ),
    );
    (
        admitted.expect("the owner admits the join"),
        joined.expect("the joiner joins"),
    )
}

/// The name `account`'s member list shows for `member` in `room_id` now;
/// `None` while it names none, or lists no such member.
fn name_of(account: &TestAccount, room_id: RoomId, member: AccountId) -> Option<String> {
    account
        .app
        .scoped_rooms()
        .space_members(room_id)
        .ok()?
        .into_iter()
        .find(|listed| listed.account_id == member)?
        .display_name
}

/// What `account`'s member list states of `member`'s profile photo in
/// `room_id` now -- `has_avatar` and the card's `profile_revision` (test
/// round 1, T9); `None` while it lists no such member.
fn photo_mark_of(
    account: &TestAccount,
    room_id: RoomId,
    member: AccountId,
) -> Option<(bool, Option<u64>)> {
    account
        .app
        .scoped_rooms()
        .space_members(room_id)
        .ok()?
        .into_iter()
        .find(|listed| listed.account_id == member)
        .map(|listed| (listed.has_avatar, listed.profile_revision))
}

/// A card of `account` in `room_id` under its current manifest, which its
/// sessions present, signed by its device.
fn signed_card(
    account: &TestAccount,
    room_id: RoomId,
    revision: u64,
    name: &str,
) -> RoomMemberProfileCard {
    let authority = account
        .app
        .current_manifest_authority(account.account_id())
        .expect("the account's authority");
    let manifest = authority.manifest();
    account
        .device
        .sign_room_member_profile_card(RoomMemberProfileCardUnsigned {
            version: WireVersion::new(),
            room_id,
            account_id: account.account_id(),
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            signer_device_id: account.device.device_id(),
            signer_device_generation: account.device.generation(),
            signer_public_key: account.device.signing_key().public_key(),
            profile_revision: revision,
            display_name: ProfileDisplayName::new(name.to_owned()).expect("a name"),
            issued_at_ms: voice_presence::presence_now_ms().expect("the presence clock"),
            friend_code: None,
            small_avatar: None,
        })
        .expect("sign a card")
}

/// A `MemberProfiles` frame of `cards` on `room_id`'s topic.
fn member_profiles(room_id: RoomId, cards: Vec<RoomMemberProfileCard>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::MemberProfiles {
        topic: space_topic(room_id),
        cards: RoomScopedMemberProfileCards::new(cards).expect("bounded cards"),
    }
}

/// The name a `MemberProfiles` frame carries for `account_id`, if `kind` is
/// one carrying its card.
fn carried_name(kind: &RoomScopedFrameKind, account_id: AccountId) -> Option<String> {
    let RoomScopedFrameKind::MemberProfiles { cards, .. } = kind else {
        return None;
    };
    cards
        .as_slice()
        .iter()
        .find(|card| card.unsigned.account_id == account_id)
        .map(|card| card.unsigned.display_name.as_str().to_owned())
}

/// Whether the owner's store holds a card of `member` in `room_id`.
fn stores_card_of(owner: &TestAccount, room_id: RoomId, member: AccountId) -> bool {
    owner
        .app
        .store()
        .room_scoped_member_profiles(room_id)
        .expect("read the stored cards")
        .iter()
        .any(|card| card.unsigned.account_id == member)
}

/// Plan slice S47b: a device joining a Space and the Space's owner each show
/// the other's display name within seconds of the join, over the join's own
/// session, and each shows its own name from its profile.
#[tokio::test(start_paused = true)]
async fn a_joiner_and_the_owner_see_each_other_s_names() {
    let owner = TestAccount::create("s47b-join-owner", "Owner").await;
    let joiner = TestAccount::create("s47b-join-joiner", "Joiner").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);
    let (owner_id, joiner_id) = (owner.account_id(), joiner.account_id());

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (70, 71)).await;
    let owner_sees = || name_of(&owner, room_id, joiner_id).as_deref() == Some("Joiner");
    assert!(
        eventually(LIVE_BOUND, owner_sees).await,
        "the owner never showed the joiner's name"
    );
    let joiner_sees = || name_of(&joiner, room_id, owner_id).as_deref() == Some("Owner");
    assert!(
        eventually(LIVE_BOUND, joiner_sees).await,
        "the joiner never showed the owner's name"
    );
    assert_eq!(name_of(&owner, room_id, owner_id).as_deref(), Some("Owner"));
    assert_eq!(
        name_of(&joiner, room_id, joiner_id).as_deref(),
        Some("Joiner")
    );

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Plan slice S47b: a member that renames itself announces its new card to
/// its sessions (what the profile publication runtime does when the profile
/// revision moves), and its peer shows the new name.
#[tokio::test(start_paused = true)]
async fn a_renamed_member_s_new_name_reaches_its_peers() {
    let owner = TestAccount::create("s47b-rename-owner", "Owner").await;
    let joiner = TestAccount::create("s47b-rename-joiner", "Joiner").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);
    let joiner_id = joiner.account_id();

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (72, 73)).await;
    let first = || name_of(&owner, room_id, joiner_id).as_deref() == Some("Joiner");
    assert!(
        eventually(LIVE_BOUND, first).await,
        "the owner never showed the joiner's first name"
    );

    joiner.rename("Joiner Renamed", 3_000);
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    let renamed = || name_of(&owner, room_id, joiner_id).as_deref() == Some("Joiner Renamed");
    assert!(
        eventually(LIVE_BOUND, renamed).await,
        "the owner never showed the joiner's new name"
    );

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Plan slice S47b: a forged card, a card of an account that is no member,
/// and a card naming the owner itself are all dropped; the member's own
/// card is taken, and an older revision of it after that changes nothing.
#[tokio::test(start_paused = true)]
async fn only_a_member_s_own_newer_card_is_taken() {
    let owner = TestAccount::create("s47b-invalid-owner", "Owner").await;
    let member = TestAccount::create("s47b-invalid-member", "Member").await;
    let stranger = TestAccount::create("s47b-invalid-stranger", "Stranger").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let (owner_id, member_id) = (owner.account_id(), member.account_id());

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (74, 75)).await;
    let mut forged = signed_card(&member, room_id, 5, "Member");
    forged.unsigned.display_name = ProfileDisplayName::new("Mallory".to_owned()).unwrap();
    let mut wrong_signature = signed_card(&member, room_id, 6, "Member");
    wrong_signature.device_signature = Ed25519Signature::from_bytes([1; 64]);
    peer.start(member_profiles(room_id, vec![forged])).await;
    peer.write(member_profiles(room_id, vec![wrong_signature]))
        .await;
    let mut foreign = vec![
        signed_card(&owner, room_id, 9, "Not the Owner"),
        signed_card(&stranger, room_id, 1, "Stranger"),
    ];
    foreign.sort_by_key(|card| card.unsigned.account_id);
    peer.write(member_profiles(room_id, foreign)).await;
    settle().await;
    assert!(!stores_card_of(&owner, room_id, member_id));
    assert!(!stores_card_of(&owner, room_id, stranger.account_id()));
    assert!(!stores_card_of(&owner, room_id, owner_id));
    assert_eq!(name_of(&owner, room_id, member_id), None);
    assert_eq!(name_of(&owner, room_id, owner_id).as_deref(), Some("Owner"));

    peer.write(member_profiles(
        room_id,
        vec![signed_card(&member, room_id, 7, "Member")],
    ))
    .await;
    let taken = || name_of(&owner, room_id, member_id).as_deref() == Some("Member");
    assert!(
        eventually(LIVE_BOUND, taken).await,
        "the member's valid card was dropped"
    );
    peer.write(member_profiles(
        room_id,
        vec![signed_card(&member, room_id, 6, "Older")],
    ))
    .await;
    settle().await;
    assert_eq!(
        name_of(&owner, room_id, member_id).as_deref(),
        Some("Member")
    );

    peer.stop().await;
}

/// Plan slice S47b: a removed member's stored card is dropped, and it shows
/// no name any more.
#[tokio::test(start_paused = true)]
async fn a_removed_member_s_card_is_dropped() {
    let owner = TestAccount::create("s47b-removed-owner", "Owner").await;
    let member = TestAccount::create("s47b-removed-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let member_id = member.account_id();

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (76, 77)).await;
    let card = signed_card(&member, room_id, member.profile_revision(), "Member");
    peer.start(member_profiles(room_id, vec![card])).await;
    let stored = || stores_card_of(&owner, room_id, member_id);
    assert!(
        eventually(LIVE_BOUND, stored).await,
        "the member's card was never stored"
    );

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, member_id, 5_000)
        .expect("the owner kicks the member");
    let dropped = || !stores_card_of(&owner, room_id, member_id);
    assert!(
        eventually(LIVE_BOUND, dropped).await,
        "the removed member's card stayed"
    );
    assert_eq!(name_of(&owner, room_id, member_id), None);

    peer.stop().await;
}

/// Plan slice S47b: a session greets a member with the owner's card; once
/// the member is removed, the session sends it no card -- neither a renamed
/// owner's announcement nor an answer to its request.
#[tokio::test(start_paused = true)]
async fn a_non_member_session_receives_no_card() {
    let owner = TestAccount::create("s47b-outsider-owner", "Owner").await;
    let member = TestAccount::create("s47b-outsider-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let (owner_id, member_id) = (owner.account_id(), member.account_id());

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (78, 79)).await;
    let card = signed_card(&member, room_id, member.profile_revision(), "Member");
    peer.start(member_profiles(room_id, vec![card])).await;
    let stored = || stores_card_of(&owner, room_id, member_id);
    assert!(
        eventually(LIVE_BOUND, stored).await,
        "the member's card was never stored"
    );
    let greeted = peer
        .next_frame(LIVE_BOUND, |kind| carried_name(kind, owner_id))
        .await;
    assert_eq!(greeted.as_deref(), Some("Owner"), "a member is greeted");

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, member_id, 5_000)
        .expect("the owner kicks the member");
    // The owner's Space task dropped the member once it saw the kick.
    let dropped = || !stores_card_of(&owner, room_id, member_id);
    assert!(
        eventually(LIVE_BOUND, dropped).await,
        "the kick never landed"
    );
    settle().await;
    owner.rename("Owner Renamed", 6_000);
    owner
        .app
        .scoped_rooms()
        .announce_member_profile(&owner.device);
    // The owner may have ended the session by now; either way it answers
    // nothing.
    let _ = peer
        .try_write(RoomScopedFrameKind::MemberProfilesRequest {
            topic: space_topic(room_id),
        })
        .await;
    let after = peer
        .next_frame(Duration::from_secs(30), |kind| {
            matches!(kind, RoomScopedFrameKind::MemberProfiles { .. }).then_some(())
        })
        .await;
    assert_eq!(after, None, "a removed member received a card");

    peer.stop().await;
}

/// SYNC-ROBUST: an answer of member cards the writer refused a frame of goes
/// out again on the session's next round, so the peer does not go without
/// names for the session. A stand-in session's writer queue is filled past
/// its reply cap first, so the owner's answer to the member's request is
/// refused; once the queue is written, the round's retry sends the owner's
/// card.
#[tokio::test(start_paused = true)]
async fn a_refused_profile_answer_is_sent_again() {
    let owner = TestAccount::create("sr-a2-profile-owner", "Owner").await;
    let member = TestAccount::create("sr-a2-profile-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let member_id = member.account_id();
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let session_gossip = gossip::SessionGossip::join(&owner.app, room_id, member_id, &queue)
        .expect("register the member's stand-in session");
    let profiles = member_profiles::SessionMemberProfiles::join(
        &owner.app,
        room_id,
        member_id,
        &session_gossip,
        &owner.device,
    )
    .expect("the session's member profiles");
    settle().await;

    // `WantOps` frames, never written, until the reply classes refuse one:
    // two-kilobyte ones first, then one-id ones, so what room is left is
    // smaller than any card frame.
    let want = |ids: u8| RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::WantOps {
            operation_ids: RoomScopedWantOpsList::new(
                (1..=ids)
                    .map(|seed| RoomOperationId::from_bytes([seed; 32]))
                    .collect(),
            )
            .expect("bounded wanted ids"),
        },
    };
    for ids in [64, 1] {
        while queue
            .enqueue_required(want(ids))
            .expect("encode the WantOps")
        {}
    }
    let card = RoomScopedFrame {
        version: WireVersion::new(),
        kind: member_profiles(
            room_id,
            vec![signed_card(
                &owner,
                room_id,
                owner.profile_revision(),
                "Owner",
            )],
        ),
    };
    assert!(
        !queue.enqueue_live(card).expect("encode the card"),
        "the full reply classes refuse a card frame"
    );
    let mut held = Vec::new();
    while let Ok(queued) = frames.try_recv() {
        held.push(queued);
    }
    let owner_named = |frames: &mut mpsc::UnboundedReceiver<sync::QueuedFrame>| {
        let mut named = false;
        while let Ok(queued) = frames.try_recv() {
            named |=
                carried_name(&queued.frame.kind, owner.account_id()).as_deref() == Some("Owner");
        }
        named
    };

    profiles
        .requested(space_topic(room_id), &queue)
        .expect("answering never errors");
    assert!(
        !owner_named(&mut frames),
        "the full queue refused the answer"
    );
    for queued in held {
        queue.written_for_test(queued);
    }
    profiles.retry(&queue).expect("retrying never errors");
    assert!(
        owner_named(&mut frames),
        "the round's retry sends the owner's card"
    );
}

/// A friend invite of `account`, well formed but signed by no one: what the
/// friend code stands for does not matter to the member cards.
fn friend_invite_of(account: &TestAccount) -> FriendInvite {
    FriendInvite::new(HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            version: WireVersion::new(),
            account_id: account.account_id(),
            rotation_epoch: 1,
            signer_device_id: DeviceId::from_bytes([2; 32]),
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKey::from_bytes([3; 32]),
            iroh_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
            route: None,
            manifest_id: ManifestId::from_bytes([6; 32]),
            manifest_generation: 1,
            inline_manifest_proof: None,
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([7; 32]),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).expect("empty"),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).expect("empty"),
            mailbox_inbox_id: MailboxInboxId::from_bytes([8; 32]),
            friend_submission_secret: FriendSubmissionSecret::from_bytes([9; 16]),
        },
        device_signature: Ed25519Signature::from_bytes([10; 64]),
    })
    .expect("a well-formed invite")
}

/// Plan slice FF1: a member's personal friend code reaches its peers in its
/// member card without a rename -- the same profile revision with another
/// code, issued later, supersedes the stored card -- so any member can send
/// it a friend request.
#[tokio::test(start_paused = true)]
async fn a_member_s_friend_code_reaches_its_peers_without_a_rename() {
    let owner = TestAccount::create("ff1-code-owner", "Owner").await;
    let joiner = TestAccount::create("ff1-code-joiner", "Joiner").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);
    let joiner_id = joiner.account_id();

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (82, 83)).await;
    let named = || name_of(&owner, room_id, joiner_id).as_deref() == Some("Joiner");
    assert!(
        eventually(LIVE_BOUND, named).await,
        "the owner never showed the joiner's name"
    );
    let shared = || {
        owner
            .app
            .scoped_rooms()
            .member_friend_code(room_id, joiner_id)
            .expect("read the member's card")
    };
    assert_eq!(shared(), None);

    // The new card must be issued later than the one the join sent.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let registry = MemoryShortCodeRegistry::default();
    let code = joiner
        .app
        .short_codes()
        .friend_code(&registry, &friend_invite_of(&joiner))
        .await
        .expect("publish the friend code");
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    assert!(
        eventually(LIVE_BOUND, || shared() == Some(code)).await,
        "the owner never held the joiner's friend code"
    );
    assert_eq!(
        name_of(&owner, room_id, joiner_id).as_deref(),
        Some("Joiner")
    );

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

/// A 2x2 RGBA8 PNG photo, distinct per `marker`.
fn photo(marker: u8) -> ProfileSmallAvatar {
    use image::ImageEncoder;

    let mut encoded = Vec::new();
    image::codecs::png::PngEncoder::new(&mut encoded)
        .write_image(&[marker; 16], 2, 2, image::ExtendedColorType::Rgba8)
        .expect("encode a photo");
    ProfileSmallAvatar::new(encoded).expect("a small photo")
}

/// Test round 1, T9: a member that sets a profile photo announces its new
/// card, and its peer holds the photo -- as `HubApp::profile_avatar` reads
/// it for a Space member that is no friend -- beside its name; once the
/// member removes the photo, the peer holds none. The peer's member list
/// states each step without reading a photo: `has_avatar`, and the card's
/// profile revision, which moves with every change; the member's own list
/// states its own profile.
#[tokio::test(start_paused = true)]
async fn a_member_s_photo_reaches_its_peers_and_so_does_its_removal() {
    let owner = TestAccount::create("t9-photo-owner", "Owner").await;
    let joiner = TestAccount::create("t9-photo-joiner", "Joiner").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);
    let joiner_id = joiner.account_id();

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (84, 85)).await;
    let named = || name_of(&owner, room_id, joiner_id).as_deref() == Some("Joiner");
    assert!(
        eventually(LIVE_BOUND, named).await,
        "the owner never showed the joiner's name"
    );
    let held_photo = || {
        owner
            .app
            .scoped_rooms()
            .member_avatar(joiner_id)
            .and_then(|(_, avatar)| avatar)
    };
    assert_eq!(held_photo(), None);
    assert_eq!(owner.app.profile_avatar(joiner_id).expect("read"), None);
    // The card that named the joiner carries no photo yet.
    let (has_avatar, named_revision) =
        photo_mark_of(&owner, room_id, joiner_id).expect("the owner lists the joiner");
    assert!(!has_avatar);
    let named_revision = named_revision.expect("the owner holds the joiner's card");

    joiner.set_profile("Joiner", ProfileAvatarUpdate::Set(photo(7)), 3_000);
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    assert!(
        eventually(LIVE_BOUND, || held_photo() == Some(photo(7))).await,
        "the owner never held the joiner's photo"
    );
    assert_eq!(
        owner.app.profile_avatar(joiner_id).expect("read"),
        Some(photo(7))
    );
    assert_eq!(
        name_of(&owner, room_id, joiner_id).as_deref(),
        Some("Joiner")
    );
    let photo_revision = joiner.profile_revision();
    assert!(photo_revision > named_revision);
    assert_eq!(
        photo_mark_of(&owner, room_id, joiner_id),
        Some((true, Some(photo_revision))),
        "the owner's member list states the joiner's photo and its revision"
    );
    assert_eq!(
        photo_mark_of(&joiner, room_id, joiner_id),
        Some((true, Some(photo_revision))),
        "the joiner's own row states its own profile"
    );

    joiner.set_profile("Joiner", ProfileAvatarUpdate::Remove, 4_000);
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    let removed = || {
        owner
            .app
            .scoped_rooms()
            .member_avatar(joiner_id)
            .is_some_and(|(_, avatar)| avatar.is_none())
    };
    assert!(
        eventually(LIVE_BOUND, removed).await,
        "the owner still held the joiner's removed photo"
    );
    assert_eq!(owner.app.profile_avatar(joiner_id).expect("read"), None);
    let removed_revision = joiner.profile_revision();
    assert!(removed_revision > photo_revision);
    assert_eq!(
        photo_mark_of(&owner, room_id, joiner_id),
        Some((false, Some(removed_revision))),
        "the owner's member list states the removal at the newer revision"
    );

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}
