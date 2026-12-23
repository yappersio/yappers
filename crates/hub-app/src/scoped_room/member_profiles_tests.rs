//! In-process tests for plan slice S47b and P-PRESENCE-SCALE section 3:
//! member display names and photos (`super::member_profiles`) over real
//! sessions on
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

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domain::{ProfileDisplayName, ProfileSmallAvatar},
    friend_invite::FriendInvite,
    ids::{AccountId, RoomId, RoomOperationId, RoomScopeId},
    message::MessageType,
    room_member_profile_card::{
        MemberCardExt, MemberInvite, MemberPhoto, RoomMemberProfileCard,
        RoomMemberProfileCardUnsigned,
    },
    room_scope::derive_room_scope_id,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedMemberProfileCards, RoomScopedWantOpsList, RoomScopedWantedCard,
        RoomScopedWantedCards,
    },
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, FilesystemBlobStore, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener,
    ScopedSendStream, read_frame_generic, short_code_registry::MemoryShortCodeRegistry,
    write_frame_generic,
};
use hub_store::LocalIdentity;
use tokio::sync::mpsc;

use crate::{
    FriendRequestSources, HubApp, InitialVaultProtector, ProfileAvatarUpdate, ProfileUpdate,
    friend_request_policy::SourceVerdict, short_codes::FriendCodeForm,
};

use super::{
    EstablishedScopedSession, ScopedInviteTicket, ScopedMemberPhoto,
    attachment_permit::ScopedAttachmentPermitOutcome, authoring, gossip, join, member_profiles,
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
    async fn restart(self, password: &str) -> Self {
        let Self { _dir, app, .. } = self;
        drop(app);
        let app = Arc::new(HubApp::open(Some(_dir.path())).expect("reopen app"));
        let identity = app.store().local_identity().unwrap().unwrap();
        let unlocked = app
            .unlock_local_device_password(&VaultPassword::new(password), 3_000)
            .expect("unlock restarted device");
        let node = unlocked.bind(EndpointMode::LocalOnly).await.unwrap();
        let device = node.shared_signing_device();
        Self {
            _dir,
            app,
            identity,
            device,
        }
    }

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

    /// The iroh endpoint this device's manifest entry names (TH-35).
    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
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
                    automated: None,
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

/// TH-35: one connected pair of `ScopedLink`s between two given endpoints --
/// the ones two devices' manifest entries name, as a session requires.
async fn dial_between(
    network: &MemoryNetwork,
    dialer_id: hub_core::ids::IrohEndpointId,
    listener_id: hub_core::ids::IrohEndpointId,
) -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let listener_public =
        iroh::EndpointId::from_bytes(listener_id.as_bytes()).expect("a valid endpoint key");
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
    _seeds: (u8, u8),
) -> (Arc<dyn ScopedLink>, sync::ScopedSyncHandle) {
    let (member_link, owner_link) =
        dial_between(network, member.endpoint_id(), owner.endpoint_id()).await;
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
    _seeds: (u8, u8),
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
    let (joiner_link, owner_link) =
        dial_between(network, joiner.endpoint_id(), owner.endpoint_id()).await;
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
    signed_photo_card(account, room_id, revision, name, None)
}

/// [`signed_card`] naming `photo`.
fn signed_photo_card(
    account: &TestAccount,
    room_id: RoomId,
    revision: u64,
    name: &str,
    photo: Option<MemberPhoto>,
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
            ext: MemberCardExt {
                photo,
                ..MemberCardExt::default()
            },
        })
        .expect("sign a card")
}

/// #150: [`signed_card`] carrying `invite`.
fn signed_card_with_optional_invite(
    account: &TestAccount,
    room_id: RoomId,
    revision: u64,
    name: &str,
    invite: Option<MemberInvite>,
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
            ext: MemberCardExt {
                invite,
                ..MemberCardExt::default()
            },
        })
        .expect("sign a card")
}

/// #150: [`signed_card`] carrying `sealed_at_ms`'s member invite.
fn signed_card_with_invite(
    account: &TestAccount,
    room_id: RoomId,
    revision: u64,
    name: &str,
    sealed_at_ms: u64,
) -> RoomMemberProfileCard {
    signed_card_with_optional_invite(
        account,
        room_id,
        revision,
        name,
        Some(MemberInvite {
            sealed_at_ms,
            code: [0x12; 16],
        }),
    )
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
        .room_scoped_member_names(room_id)
        .expect("read the stored names")
        .iter()
        .any(|name| name.account_id == member)
}

/// A `MemberCardsRequest` on `room_id`'s topic for `wanted`, each account
/// with the manifest generation and profile revision held of it.
fn cards_request_at_generation(
    room_id: RoomId,
    mut wanted: Vec<(AccountId, u32, u64)>,
) -> RoomScopedFrameKind {
    wanted.sort_unstable();
    RoomScopedFrameKind::MemberCardsRequest {
        topic: space_topic(room_id),
        wanted: RoomScopedWantedCards::new(
            wanted
                .into_iter()
                .map(
                    |(account_id, held_manifest_generation, held_revision)| RoomScopedWantedCard {
                        account_id,
                        held_manifest_generation,
                        held_revision,
                        held_invite_sealed_at_ms: 0,
                    },
                )
                .collect(),
        )
        .expect("bounded wanted cards"),
    }
}

/// A `MemberCardsRequest` on `room_id`'s topic for `wanted`, each account
/// with the profile revision held of it.
/// #150: a card request naming the manifest generation, profile revision and
/// invite seal held of each account.
fn cards_request_with_invite(
    room_id: RoomId,
    mut wanted: Vec<(AccountId, u32, u64, u64)>,
) -> RoomScopedFrameKind {
    wanted.sort_unstable();
    RoomScopedFrameKind::MemberCardsRequest {
        topic: space_topic(room_id),
        wanted: RoomScopedWantedCards::new(
            wanted
                .into_iter()
                .map(
                    |(account_id, held_manifest_generation, held_revision, seal)| {
                        RoomScopedWantedCard {
                            account_id,
                            held_manifest_generation,
                            held_revision,
                            held_invite_sealed_at_ms: seal,
                        }
                    },
                )
                .collect(),
        )
        .expect("bounded wanted cards"),
    }
}

fn cards_request(room_id: RoomId, mut wanted: Vec<(AccountId, u64)>) -> RoomScopedFrameKind {
    wanted.sort_unstable();
    RoomScopedFrameKind::MemberCardsRequest {
        topic: space_topic(room_id),
        wanted: RoomScopedWantedCards::new(
            wanted
                .into_iter()
                .map(|(account_id, held_revision)| RoomScopedWantedCard {
                    account_id,
                    held_manifest_generation: 0,
                    held_revision,
                    held_invite_sealed_at_ms: 0,
                })
                .collect(),
        )
        .expect("bounded wanted cards"),
    }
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

    let state = super::governance::state(&owner.app, room_id).unwrap();
    let selected = super::member_profiles::member_display_names(
        &owner.app,
        room_id,
        &state,
        owner_id,
        [joiner_id, joiner_id, AccountId::from_bytes([99; 32])],
    );
    assert_eq!(
        selected.len(),
        1,
        "only requested current members are copied"
    );
    assert_eq!(selected.get(&joiner_id).map(String::as_str), Some("Joiner"));
    assert!(
        !selected.contains_key(&owner_id),
        "local profile is not added unless requested"
    );
    assert_eq!(
        super::member_profiles::member_display_name(
            &owner.app, room_id, &state, owner_id, owner_id
        )
        .as_deref(),
        Some("Owner")
    );

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

/// DUR-3: permitted loss of a None-committed card and its derived names row.
/// This models volatile-row loss; it does not exercise OS power-loss timing.
#[tokio::test(start_paused = true)]
async fn lost_member_profile_cache_is_refetched_after_restart_over_an_authenticated_session() {
    let password = "as7-cache-owner";
    let owner = TestAccount::create(password, "Owner").await;
    let member = TestAccount::create("as7-cache-member", "Member").await;
    let (room_id, ticket) = space_inviting(&owner, &member);
    let member_id = member.account_id();
    let network = MemoryNetwork::new();
    let (owner_session, member_session) =
        fresh_join(&network, &owner, &member, room_id, &ticket, (102, 103)).await;
    assert!(
        eventually(LIVE_BOUND, || name_of(&owner, room_id, member_id)
            .as_deref()
            == Some("Member"))
        .await
    );
    let cached = owner
        .app
        .store()
        .room_scoped_member_cards(room_id, &[member_id])
        .unwrap();
    assert_eq!(cached.len(), 1);
    let revision = cached[0].unsigned.profile_revision;
    assert!(revision > 0);
    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;

    // Use the existing paired-cache deletion to deterministically model the permitted
    // loss of these two None rows only, without changing signed membership/profile data.
    assert_eq!(
        owner
            .app
            .store()
            .delete_room_scoped_member_profiles(room_id, &[member_id])
            .unwrap(),
        1
    );
    let owner = owner.restart(password).await;
    assert!(
        owner
            .app
            .store()
            .room_scoped_member_cards(room_id, &[member_id])
            .unwrap()
            .is_empty()
    );
    assert!(!stores_card_of(&owner, room_id, member_id));
    assert_eq!(name_of(&owner, room_id, member_id), None);
    assert!(
        owner
            .app
            .scoped_rooms()
            .space_members(room_id)
            .unwrap()
            .iter()
            .any(|listed| listed.account_id == member_id),
        "cache loss must not remove membership"
    );

    // No card greeting is sent by this hand-driven, authenticated peer. The real
    // owner session must request the lost revision before we answer over the wire.
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (104, 105)).await;
    peer.start(cards_request(room_id, vec![(owner.account_id(), 0)]))
        .await;
    let wanted = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::MemberCardsRequest { wanted, .. } => {
                Some(wanted.as_slice().to_vec())
            }
            _ => None,
        })
        .await;
    assert_eq!(
        wanted,
        Some(vec![RoomScopedWantedCard {
            account_id: member_id,
            held_manifest_generation: 0,
            held_revision: 0,
            held_invite_sealed_at_ms: 0,
        }])
    );
    assert!(
        !stores_card_of(&owner, room_id, member_id),
        "the handshake/request alone cannot recreate a signed card"
    );
    peer.write(member_profiles(room_id, cached)).await;
    assert!(
        eventually(LIVE_BOUND, || name_of(&owner, room_id, member_id)
            .as_deref()
            == Some("Member"))
        .await
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_member_cards(room_id, &[member_id])
            .unwrap()[0]
            .unsigned
            .profile_revision,
        revision
    );
    let names = owner.app.store().room_scoped_member_names(room_id).unwrap();
    assert_eq!(
        names
            .iter()
            .find(|name| name.account_id == member_id)
            .unwrap()
            .profile_revision,
        revision
    );
    peer.stop().await;
}

/// SW-16: has `account`'s store open its database again in place, as after a
/// disk that was full for a moment: a write that waits for the disk fails,
/// and the next store use opens the file again as the last durable commit
/// left it.
fn reopen_after_a_full_disk(account: &TestAccount, room_id: RoomId) {
    let store = account.app.store();
    let reopens = store.database_reopens();
    store.set_disk_full_for_test(true);
    assert!(
        store.sync_room_scoped_last_seen().is_err(),
        "the disk is full"
    );
    store.set_disk_full_for_test(false);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while store.database_reopens() == reopens {
        assert!(
            std::time::Instant::now() < deadline,
            "the database never opened again: {:?}",
            store.database_reopen_error()
        );
        let _ = store.room_scoped_last_seen(room_id);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// SW-16: a reopen of the store's database after an I/O error loses the
/// member profile cards not on disk yet -- modeled here by deleting the
/// member's card and putting that on disk before the reopen. The names the
/// owner kept go once the reopen is handled, so its member list reads the
/// store again, and its next session asks for the lost card as at a
/// restart.
#[tokio::test(start_paused = true)]
async fn a_store_reopen_forgets_the_kept_names_and_asks_for_the_lost_card() {
    let owner = TestAccount::create("sw16-cards-owner", "Owner").await;
    let member = TestAccount::create("sw16-cards-member", "Member").await;
    let (room_id, ticket) = space_inviting(&owner, &member);
    let member_id = member.account_id();
    let network = MemoryNetwork::new();
    let (owner_session, member_session) =
        fresh_join(&network, &owner, &member, room_id, &ticket, (114, 115)).await;
    assert!(
        eventually(LIVE_BOUND, || name_of(&owner, room_id, member_id)
            .as_deref()
            == Some("Member"))
        .await
    );
    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;

    let store = owner.app.store();
    assert_eq!(
        store
            .delete_room_scoped_member_profiles(room_id, &[member_id])
            .unwrap(),
        1
    );
    store
        .sync_room_scoped_last_seen()
        .expect("put the deletion on disk");
    reopen_after_a_full_disk(&owner, room_id);
    assert!(!stores_card_of(&owner, room_id, member_id));
    super::relayed_flush::publish_durable(&owner.app);
    assert_eq!(
        name_of(&owner, room_id, member_id),
        None,
        "the kept names went with the reopen"
    );

    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (116, 117)).await;
    peer.start(cards_request(room_id, vec![(owner.account_id(), 0)]))
        .await;
    let wanted = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::MemberCardsRequest { wanted, .. } => {
                Some(wanted.as_slice().to_vec())
            }
            _ => None,
        })
        .await;
    assert_eq!(
        wanted,
        Some(vec![RoomScopedWantedCard {
            account_id: member_id,
            held_manifest_generation: 0,
            held_revision: 0,
            held_invite_sealed_at_ms: 0,
        }])
    );
    peer.stop().await;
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

/// The automated-account flag travels with a member's card: once the joiner declares itself a
/// bot, the owner's member list marks it and counts one bot, the joiner's own list too (from its
/// profile), and declaring it a person again clears both.
#[tokio::test(start_paused = true)]
async fn a_member_s_bot_flag_reaches_its_peers_and_the_bot_count() {
    let owner = TestAccount::create("bot-flag-owner", "Owner").await;
    let joiner = TestAccount::create("bot-flag-joiner", "Helper").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);
    let joiner_id = joiner.account_id();

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (74, 75)).await;
    let listed = |account: &TestAccount| {
        account
            .app
            .scoped_rooms()
            .space_members_page(room_id, None, 10)
            .ok()
            .map(|page| {
                let flagged = page
                    .members
                    .iter()
                    .find(|member| member.account_id == joiner_id)
                    .map(|member| member.automated);
                (flagged, page.bots)
            })
    };
    let named = || name_of(&owner, room_id, joiner_id).as_deref() == Some("Helper");
    assert!(
        eventually(LIVE_BOUND, named).await,
        "the owner never named the joiner"
    );
    assert_eq!(listed(&owner), Some((Some(false), 0)), "a person is no bot");

    joiner
        .app
        .profile_authoring()
        .set_automated_account(&joiner.device, true, 3_000)
        .expect("declare the account a bot");
    // The profile publication runtime announces every new revision, which also drops the
    // kept local profile.
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    assert_eq!(
        listed(&joiner),
        Some((Some(true), 1)),
        "the bot's own list marks it"
    );
    let flagged = || listed(&owner) == Some((Some(true), 1));
    assert!(
        eventually(LIVE_BOUND, flagged).await,
        "the owner never saw the joiner's bot flag"
    );
    assert_eq!(
        name_of(&owner, room_id, joiner_id).as_deref(),
        Some("Helper")
    );

    joiner
        .app
        .profile_authoring()
        .set_automated_account(&joiner.device, false, 4_000)
        .expect("declare the account a person again");
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    let cleared = || listed(&owner) == Some((Some(false), 0));
    assert!(
        eventually(LIVE_BOUND, cleared).await,
        "the owner kept a cleared bot flag"
    );

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

/// docs/design/bot-mcp.md 5.8: the AI-operated flag travels with a bot's card like its bot flag:
/// the owner's member list marks the bot AI-operated once it says so, and clears it again.
#[tokio::test(start_paused = true)]
async fn a_bot_s_ai_flag_reaches_its_peers() {
    let owner = TestAccount::create("ai-flag-owner", "Owner").await;
    let joiner = TestAccount::create("ai-flag-joiner", "Helper").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);
    let joiner_id = joiner.account_id();

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (76, 77)).await;
    let listed = |account: &TestAccount| {
        account
            .app
            .scoped_rooms()
            .space_members_page(room_id, None, 10)
            .ok()
            .and_then(|page| {
                page.members
                    .iter()
                    .find(|member| member.account_id == joiner_id)
                    .map(|member| (member.automated, member.ai_operated))
            })
    };
    let named = || name_of(&owner, room_id, joiner_id).as_deref() == Some("Helper");
    assert!(
        eventually(LIVE_BOUND, named).await,
        "the owner never named the joiner"
    );

    let authoring = joiner.app.profile_authoring();
    authoring
        .set_automated_account(&joiner.device, true, 3_000)
        .expect("declare the account a bot");
    authoring
        .set_ai_operated(&joiner.device, true, 3_001)
        .expect("declare the bot AI-operated");
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    assert_eq!(
        listed(&joiner),
        Some((true, true)),
        "the bot's own list marks it"
    );
    let flagged = || listed(&owner) == Some((true, true));
    assert!(
        eventually(LIVE_BOUND, flagged).await,
        "the owner never saw the joiner's AI flag"
    );

    authoring
        .set_ai_operated(&joiner.device, false, 4_000)
        .expect("clear the AI flag");
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    let cleared = || listed(&owner) == Some((true, false));
    assert!(
        eventually(LIVE_BOUND, cleared).await,
        "the owner kept a cleared AI flag"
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

/// #150: once its mailbox discovery is confirmed and it belongs to a Space,
/// this device puts its member code on its own card; with Space friend
/// requests off, the card carries no invite at all.
#[tokio::test(start_paused = true)]
async fn this_device_s_card_carries_its_member_code_once_the_mailbox_is_confirmed() {
    let owner = TestAccount::create("wire3-card-code-owner", "Owner").await;
    let member = TestAccount::create("wire3-card-code-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    install_local_card(&owner, "wire3-card-code-owner").await;
    let now = system_now_ms();
    let codes = owner.app.short_codes();
    assert!(
        codes
            .make_friend_code(&owner.device, now)
            .expect("make the friend code"),
        "a friend code was made"
    );
    assert!(
        codes.make_member_code(now).expect("make the member code"),
        "the mailbox is confirmed and the account is in a Space"
    );
    let registry = MemoryShortCodeRegistry::default();
    codes
        .publish_friend_code(&registry, FriendCodeForm::Member, now)
        .await
        .expect("publish the member code");
    let invite = codes
        .current_member_invite()
        .expect("read the book")
        .expect("the member code is sealed");
    let card = member_profiles::local_card(&owner.app, room_id, &owner.device)
        .expect("this device's card");
    assert_eq!(card.unsigned.ext.invite, Some(invite));

    owner
        .app
        .set_friend_request_sources(FriendRequestSources {
            with_code: true,
            from_spaces: false,
        })
        .expect("keep the setting");
    let card = member_profiles::local_card(&owner.app, room_id, &owner.device)
        .expect("this device's card");
    assert_eq!(card.unsigned.ext.invite, None);
}

/// #150: no member code is made without a confirmed mailbox.
#[tokio::test(start_paused = true)]
async fn no_member_code_without_a_mailbox() {
    let owner = TestAccount::create("wire3-no-mailbox-owner", "Owner").await;
    let member = TestAccount::create("wire3-no-mailbox-member", "Member").await;
    let _room_id = space_with_members(&owner, &[&member], 1_000);
    let codes = owner.app.short_codes();
    assert!(
        !codes
            .make_member_code(system_now_ms())
            .expect("check the mailbox"),
        "no member code before discovery is confirmed"
    );
    assert_eq!(codes.current_member_invite().expect("read the book"), None);
}

/// #150: resetting the permanent friend code also rotates the member code,
/// and the old member code waits for its own retirement.
#[tokio::test(start_paused = true)]
async fn rotating_the_permanent_code_rotates_the_member_code_too() {
    let owner = TestAccount::create("wire3-rotate-owner", "Owner").await;
    let member = TestAccount::create("wire3-rotate-member", "Member").await;
    let _room_id = space_with_members(&owner, &[&member], 1_000);
    install_local_card(&owner, "wire3-rotate-owner").await;
    let now = system_now_ms();
    let codes = owner.app.short_codes();
    codes
        .make_friend_code(&owner.device, now)
        .expect("make the friend code");
    codes.make_member_code(now).expect("make the member code");
    let registry = MemoryShortCodeRegistry::default();
    codes
        .publish_friend_code(&registry, FriendCodeForm::Member, now)
        .await
        .expect("publish the member code");
    let before = codes
        .current_member_invite()
        .expect("read the book")
        .expect("sealed");
    let invite = owner
        .app
        .current_friend_invite(&owner.device, "Owner")
        .expect("current friend invite");
    codes
        .rotate_permanent_friend_code(&registry, &invite, now + 1_000)
        .await
        .expect("rotate the permanent code");
    let after = codes
        .current_member_invite()
        .expect("read the book")
        .expect("the new member code is sealed");
    assert_ne!(before.code, after.code);
    let old = hub_crypto::PermanentCode::from_fingerprint(before.code).encode();
    assert!(
        matches!(
            codes.resolve(&registry, &old, now + 1_000).await,
            Err(crate::ShortCodeUseError::NotFound)
        ),
        "the old member code was not retired"
    );
}

/// #150: the newcomer-probation gate stands before any registry lookup: a
/// newcomer asking for a member whose card already carries a resolvable
/// invite is still refused.
#[tokio::test(start_paused = true)]
async fn a_newcomer_on_probation_is_still_refused_before_any_lookup() {
    let owner = TestAccount::create("wire3-probation-owner", "Owner").await;
    let member = TestAccount::create("wire3-probation-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_new_member_wait(&owner.device, room_id, 60, 2_000)
        .expect("set the new-member wait");
    let ops = authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
        .expect("read the owner's space operations");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, ops, Vec::new())
        .expect("the member imports the wait");
    let (invite, _registry) = sealed_member_invite(&owner, "wire3-probation-owner").await;
    install_local_card(&member, "wire3-probation-member").await;
    let card = signed_card_with_optional_invite(&owner, room_id, 4, "Owner", Some(invite));
    member
        .app
        .store()
        .put_room_scoped_member_profile(&card)
        .expect("store the owner's card");
    member
        .app
        .unlock_app_password(
            VaultPassword::new("wire3-probation-member"),
            system_now_ms(),
        )
        .await
        .expect("unlock the member's app password");
    let mut network =
        crate::AccountNetworkSupervisor::start(member.app.clone(), EndpointMode::LocalOnly)
            .await
            .expect("start the member's network");
    let client = network.short_code_client().expect("the short-code client");
    // The owner joined at 1,100 ms; one hour later the member is still a
    // newcomer on probation and no contact of the owner.
    let now = 1_000 + 3_600_000;
    assert!(
        !member
            .app
            .scoped_rooms()
            .may_request_member(room_id, owner.account_id(), now)
            .expect("the probation check"),
        "the member is no newcomer on probation"
    );
    let refused = client
        .member_friend_invite(room_id, owner.account_id(), now)
        .await;
    assert!(
        matches!(
            refused,
            Err(crate::AccountShortCodeError::NewcomerProbation)
        ),
        "the card lookup ran before the probation gate: {refused:?}"
    );
}

/// #150: installs `account`'s local card and publishes its member code,
/// returning the invite and the registry holding its ticket.
async fn sealed_member_invite(
    account: &TestAccount,
    password: &str,
) -> (MemberInvite, MemoryShortCodeRegistry) {
    install_local_card(account, password).await;
    let now = system_now_ms();
    let codes = account.app.short_codes();
    codes
        .make_friend_code(&account.device, now)
        .expect("make the friend code");
    codes.make_member_code(now).expect("make the member code");
    let registry = MemoryShortCodeRegistry::default();
    codes
        .publish_friend_code(&registry, FriendCodeForm::Member, now)
        .await
        .expect("publish the member code");
    let invite = codes
        .current_member_invite()
        .expect("read the book")
        .expect("the member code is sealed");
    (invite, registry)
}

/// #150: an offline member is added through the member code on its card: the
/// registry opens the code and the invite names that account, with no
/// session to the member.
#[tokio::test(start_paused = true)]
async fn an_offline_member_is_added_through_the_code_on_its_card() {
    let owner = TestAccount::create("wire3-offline-owner", "Owner").await;
    let member = TestAccount::create("wire3-offline-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let (invite, registry) = sealed_member_invite(&member, "wire3-offline-member").await;
    let card = signed_card_with_optional_invite(&member, room_id, 4, "Member", Some(invite));
    owner
        .app
        .store()
        .put_room_scoped_member_profile(&card)
        .expect("store the member's card");
    let found = owner
        .app
        .member_invite_from_card(&registry, room_id, member.account_id(), system_now_ms())
        .await
        .expect("resolve the card code")
        .expect("the card code resolves");
    assert_eq!(
        found.invite.discovery().unwrap().account_id,
        member.account_id()
    );
    assert_eq!(found.request_work_bits, 0);
}

/// #150: a lapsed or unresolvable card code falls back to the live ask, so
/// the card path returns nothing.
#[tokio::test(start_paused = true)]
async fn a_lapsed_or_unresolvable_card_code_falls_back_to_the_live_ask() {
    let owner = TestAccount::create("wire3-lapsed-owner", "Owner").await;
    let member = TestAccount::create("wire3-lapsed-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let (invite, registry) = sealed_member_invite(&member, "wire3-lapsed-member").await;
    let now = system_now_ms();
    let lapsed = signed_card_with_optional_invite(
        &member,
        room_id,
        4,
        "Member",
        Some(MemberInvite {
            sealed_at_ms: now.saturating_sub(hub_crypto::LOOKUP_TICKET_LIFETIME_MS + 1),
            code: invite.code,
        }),
    );
    owner
        .app
        .store()
        .put_room_scoped_member_profile(&lapsed)
        .expect("store the lapsed card");
    assert!(
        owner
            .app
            .member_invite_from_card(&registry, room_id, member.account_id(), now)
            .await
            .expect("the lapsed card is not an error")
            .is_none()
    );

    let card = signed_card_with_optional_invite(&member, room_id, 5, "Member", Some(invite));
    owner
        .app
        .store()
        .put_room_scoped_member_profile(&card)
        .expect("store the card");
    assert!(
        owner
            .app
            .member_invite_from_card(
                &MemoryShortCodeRegistry::default(),
                room_id,
                member.account_id(),
                now
            )
            .await
            .expect("an unreachable code is not an error")
            .is_none()
    );
}

/// #150: a card code that resolves to another account is not used.
#[tokio::test(start_paused = true)]
async fn a_card_code_that_resolves_to_another_account_is_not_used() {
    let owner = TestAccount::create("wire3-wrong-code-owner", "Owner").await;
    let member = TestAccount::create("wire3-wrong-code-member", "Member").await;
    let other = TestAccount::create("wire3-wrong-code-other", "Other").await;
    let room_id = space_with_members(&owner, &[&member, &other], 1_000);
    let (invite, registry) = sealed_member_invite(&other, "wire3-wrong-code-other").await;
    let card = signed_card_with_optional_invite(&member, room_id, 4, "Member", Some(invite));
    owner
        .app
        .store()
        .put_room_scoped_member_profile(&card)
        .expect("store the member's card");
    assert!(
        owner
            .app
            .member_invite_from_card(&registry, room_id, member.account_id(), system_now_ms())
            .await
            .expect("the code opens")
            .is_none(),
        "another account's invite was taken"
    );
}

/// #150: leaving a Space rotates the member code; the old code is retired
/// at the registry.
#[tokio::test(start_paused = true)]
async fn leaving_a_space_rotates_the_member_code_and_retires_the_old_one() {
    let owner = TestAccount::create("wire3-leave-owner", "Owner").await;
    let member = TestAccount::create("wire3-leave-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let (before, registry) = sealed_member_invite(&member, "wire3-leave-member").await;
    member
        .app
        .scoped_rooms()
        .leave_space(&member.device, room_id, 2_000)
        .expect("leave the Space");
    let codes = member.app.short_codes();
    codes
        .republish(&registry, system_now_ms())
        .await
        .expect("republish after leaving");
    let after = codes
        .current_member_invite()
        .expect("read the book")
        .expect("the new member code is sealed");
    assert_ne!(before.code, after.code);
    let old = hub_crypto::PermanentCode::from_fingerprint(before.code).encode();
    assert!(
        matches!(
            codes.resolve(&registry, &old, system_now_ms()).await,
            Err(crate::ShortCodeUseError::NotFound)
        ),
        "the old member code was not retired"
    );
}

/// #150: a card whose invite is sealed more than the allowed skew ahead of
/// this device is refused, not stored.
#[tokio::test(start_paused = true)]
async fn a_card_sealed_in_the_future_is_refused() {
    let owner = TestAccount::create("wire3-future-owner", "Owner").await;
    let member = TestAccount::create("wire3-future-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let member_id = member.account_id();
    let now = voice_presence::presence_now_ms().expect("the presence clock");
    let future = now
        .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
        .saturating_add(1_000);

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (120, 121)).await;
    peer.start(member_profiles(
        room_id,
        vec![signed_card_with_invite(
            &member, room_id, 5, "Member", future,
        )],
    ))
    .await;
    settle().await;
    assert!(!stores_card_of(&owner, room_id, member_id));
    assert_eq!(name_of(&owner, room_id, member_id), None);
    peer.stop().await;
}

/// #150: a card that wins only on its invite seal is stored for the pull,
/// never forwarded to another session, and invalidates no member row.
#[tokio::test(start_paused = true)]
async fn an_invite_only_card_is_stored_but_not_forwarded_and_invalidates_nothing() {
    let owner = TestAccount::create("wire3-invite-only-owner", "Owner").await;
    let member = TestAccount::create("wire3-invite-only-member", "Member").await;
    let observer = TestAccount::create("wire3-invite-only-observer", "Observer").await;
    let room_id = space_with_members(&owner, &[&member, &observer], 1_000);
    let member_id = member.account_id();
    let now = voice_presence::presence_now_ms().expect("the presence clock");

    let network = MemoryNetwork::new();
    let mut watcher = ManualPeer::connect(&network, &observer, &owner, room_id, (122, 123)).await;
    watcher
        .start(member_profiles(
            room_id,
            vec![signed_card(&observer, room_id, 1, "Observer")],
        ))
        .await;
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (124, 125)).await;
    peer.start(member_profiles(
        room_id,
        vec![signed_card_with_invite(&member, room_id, 5, "Member", now)],
    ))
    .await;
    let stored = || {
        owner
            .app
            .store()
            .room_scoped_member_invite(room_id, member_id)
            .expect("read the stored invite")
            .is_some_and(|invite| invite.sealed_at_ms == now)
    };
    assert!(eventually(LIVE_BOUND, stored).await);
    let _forwarded = watcher
        .next_frame(LIVE_BOUND, |kind| carried_name(kind, member_id))
        .await;
    settle().await;

    let mut invalidations = owner.app.subscribe_state_invalidations();
    peer.write(member_profiles(
        room_id,
        vec![signed_card_with_invite(
            &member,
            room_id,
            5,
            "Member",
            now + 1_000,
        )],
    ))
    .await;
    let updated = || {
        owner
            .app
            .store()
            .room_scoped_member_invite(room_id, member_id)
            .expect("read the stored invite")
            .is_some_and(|invite| invite.sealed_at_ms == now + 1_000)
    };
    assert!(eventually(LIVE_BOUND, updated).await);
    assert_eq!(
        watcher
            .next_frame(Duration::from_secs(3), |kind| carried_name(kind, member_id))
            .await,
        None,
        "an invite-only card was forwarded"
    );
    let mut invalidated = false;
    while let Ok(invalidation) = invalidations.try_recv() {
        invalidated |= invalidation.scopes.as_slice().contains(
            &crate::StateInvalidationScope::SpaceMemberProfile {
                room_id,
                account_id: member_id,
            },
        );
    }
    assert!(
        !invalidated,
        "an invite-only card invalidated its member row"
    );
    peer.stop().await;
    watcher.stop().await;
}

/// #150: a pull naming an older invite seal brings the stored card with the
/// newer one; naming it brings nothing.
#[tokio::test(start_paused = true)]
async fn a_member_list_pull_brings_a_newer_invite() {
    let owner = TestAccount::create("wire3-pull-owner", "Owner").await;
    let member = TestAccount::create("wire3-pull-member", "Member").await;
    let other = TestAccount::create("wire3-pull-other", "Other").await;
    let room_id = space_with_members(&owner, &[&member, &other], 1_000);
    let other_id = other.account_id();

    let network = MemoryNetwork::new();
    let mut from_other = ManualPeer::connect(&network, &other, &owner, room_id, (126, 127)).await;
    from_other
        .start(member_profiles(
            room_id,
            vec![signed_card_with_invite(&other, room_id, 4, "Other", 5_000)],
        ))
        .await;
    assert!(
        eventually(LIVE_BOUND, || stores_card_of(&owner, room_id, other_id)).await,
        "the other member's card was never stored"
    );

    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (128, 129)).await;
    peer.start(cards_request_with_invite(
        room_id,
        vec![(other_id, 1, 4, 4_000)],
    ))
    .await;
    let brought = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::MemberProfiles { cards, .. } => cards
                .as_slice()
                .iter()
                .find(|card| card.unsigned.account_id == other_id)
                .and_then(|card| card.unsigned.ext.invite)
                .map(|invite| invite.sealed_at_ms),
            _ => None,
        })
        .await;
    assert_eq!(brought, Some(5_000));
    peer.write(cards_request_with_invite(
        room_id,
        vec![(other_id, 1, 4, 5_000)],
    ))
    .await;
    let repeated = peer
        .next_frame(Duration::from_secs(3), |kind| match kind {
            RoomScopedFrameKind::MemberProfiles { cards, .. } => Some(
                cards
                    .as_slice()
                    .iter()
                    .any(|card| card.unsigned.account_id == other_id),
            ),
            _ => None,
        })
        .await;
    assert_eq!(repeated, None);
    peer.stop().await;
    from_other.stop().await;
}

/// G7-01: a stored card invalidates its member's row alone, never the whole
/// Space, and that row reads back by account without a page; an account that
/// is no member reads back nothing.
#[tokio::test(start_paused = true)]
async fn a_stored_card_invalidates_its_member_s_row_alone() {
    let owner = TestAccount::create("g7-row-owner", "Owner").await;
    let member = TestAccount::create("g7-row-member", "Member").await;
    let stranger = TestAccount::create("g7-row-stranger", "Stranger").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let member_id = member.account_id();

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (90, 91)).await;
    peer.start(member_profiles(
        room_id,
        vec![signed_card(&member, room_id, 5, "Member")],
    ))
    .await;
    let taken = || name_of(&owner, room_id, member_id).as_deref() == Some("Member");
    assert!(
        eventually(LIVE_BOUND, taken).await,
        "the member's first card was dropped"
    );
    settle().await;

    let mut invalidations = owner.app.subscribe_state_invalidations();
    peer.write(member_profiles(
        room_id,
        vec![signed_card(&member, room_id, 6, "Member Renamed")],
    ))
    .await;
    let renamed = || name_of(&owner, room_id, member_id).as_deref() == Some("Member Renamed");
    assert!(
        eventually(LIVE_BOUND, renamed).await,
        "the member's newer card was dropped"
    );
    let mut scopes = Vec::new();
    while let Ok(invalidation) = invalidations.try_recv() {
        scopes.extend(invalidation.scopes.as_slice().iter().copied());
    }
    assert!(
        scopes.contains(&crate::StateInvalidationScope::SpaceMemberProfile {
            room_id,
            account_id: member_id,
        }),
        "the card invalidated no row: {scopes:?}"
    );
    assert!(
        !scopes.contains(&crate::StateInvalidationScope::Space { room_id }),
        "the card invalidated the whole Space: {scopes:?}"
    );

    let rows = owner
        .app
        .scoped_rooms()
        .space_members_by_id(room_id, &[stranger.account_id(), member_id])
        .expect("the owner reads the rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].account_id, member_id);
    assert_eq!(rows[0].display_name.as_deref(), Some("Member Renamed"));
    assert_eq!(rows[0].profile_revision, Some(6));

    peer.stop().await;
}

/// Decision 2026-10-24: which of the reader's Spaces list each account, read for a batch of
/// accounts at once: every Space a member shares, none for a stranger, never the reader, and no
/// deleted Space; a Space whose governance no read has loaded is left out, never loaded here.
#[tokio::test(start_paused = true)]
async fn shared_spaces_names_each_account_s_spaces_of_the_reader() {
    let owner = TestAccount::create("shared-owner", "Owner").await;
    let member = TestAccount::create("shared-member", "Member").await;
    let other = TestAccount::create("shared-other", "Other").await;
    let stranger = TestAccount::create("shared-stranger", "Stranger").await;
    let first = space_with_members(&owner, &[&member], 1_000);
    let second = space_with_members(&owner, &[&member, &other], 5_000);
    let deleted = space_with_members(&owner, &[&member], 9_000);
    owner
        .app
        .scoped_rooms()
        .archive_space(&owner.device, deleted, 9_900)
        .expect("the owner deletes a Space");

    let shared = owner
        .app
        .scoped_rooms()
        .shared_spaces(&[
            stranger.account_id(),
            member.account_id(),
            other.account_id(),
            owner.account_id(),
        ])
        .expect("the owner reads its shared Spaces");
    let spaces = |index: usize| shared[index].1.iter().copied().collect::<BTreeSet<_>>();
    let accounts: Vec<_> = shared.iter().map(|(account_id, _)| *account_id).collect();
    assert_eq!(
        accounts,
        vec![
            stranger.account_id(),
            member.account_id(),
            other.account_id(),
            owner.account_id(),
        ]
    );
    assert!(spaces(0).is_empty(), "a stranger shares no Space");
    assert_eq!(spaces(1), BTreeSet::from([first, second]));
    assert_eq!(spaces(2), BTreeSet::from([second]));
    assert!(
        spaces(3).is_empty(),
        "the reader is never its own shared account"
    );

    // A cold room is skipped, not loaded; once any read loads it, it counts again.
    super::governance::reload(&owner.app, first);
    let rooms = owner.app.scoped_rooms();
    let cold = rooms
        .shared_spaces(&[member.account_id()])
        .expect("the owner reads its shared Spaces");
    assert_eq!(cold[0].1, vec![second], "the unloaded room was read");
    let cold_again = rooms
        .shared_spaces(&[member.account_id()])
        .expect("the owner reads its shared Spaces");
    assert_eq!(cold_again[0].1, vec![second], "the read loaded the room");
    rooms
        .space_members_by_id(first, &[member.account_id()])
        .expect("a member read loads the room");
    let warm = rooms
        .shared_spaces(&[member.account_id()])
        .expect("the owner reads its shared Spaces");
    assert_eq!(
        warm[0].1.iter().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([first, second])
    );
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
/// owner's announcement nor an answer to its card request.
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
        .try_write(cards_request(room_id, vec![(owner_id, 0)]))
        .await;
    let after = peer
        .next_frame(Duration::from_secs(30), |kind| {
            matches!(kind, RoomScopedFrameKind::MemberProfiles { .. }).then_some(())
        })
        .await;
    assert_eq!(after, None, "a removed member received a card");

    peer.stop().await;
}

/// SYNC-ROBUST: a greeting the writer refused goes out again on the
/// session's next round, so the peer does not go without the owner's name
/// for the session. A stand-in session's writer queue is filled past its
/// reply cap first, so the owner's greeting is refused; once the queue is
/// written, the round's retry sends the owner's card.
#[tokio::test(start_paused = true)]
async fn a_refused_profile_greeting_is_sent_again() {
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

    profiles.start(&queue);
    assert!(
        !owner_named(&mut frames),
        "the full queue refused the greeting"
    );
    for queued in held {
        queue.written_for_test(queued);
    }
    profiles.retry(&queue);
    assert!(
        owner_named(&mut frames),
        "the round's retry sends the owner's card"
    );
    profiles.retry(&queue);
    assert!(!owner_named(&mut frames), "a greeting goes once");
}

/// P-PRESENCE-SCALE section 3: a card request is answered with the cards
/// held that are newer than the revision it names -- the answerer's own
/// included -- and nothing of the rest.
#[tokio::test(start_paused = true)]
async fn card_request_returns_only_newer_cards() {
    let owner = TestAccount::create("ps3-request-owner", "Owner").await;
    let member = TestAccount::create("ps3-request-member", "Member").await;
    let other = TestAccount::create("ps3-request-other", "Other").await;
    let room_id = space_with_members(&owner, &[&member, &other], 1_000);
    let (owner_id, other_id) = (owner.account_id(), other.account_id());

    let network = MemoryNetwork::new();
    let mut from_other = ManualPeer::connect(&network, &other, &owner, room_id, (86, 87)).await;
    let other_card = signed_card(&other, room_id, 4, "Other");
    from_other
        .start(member_profiles(room_id, vec![other_card]))
        .await;
    let stored = || stores_card_of(&owner, room_id, other_id);
    assert!(
        eventually(LIVE_BOUND, stored).await,
        "the other member's card was never stored"
    );
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (88, 89)).await;
    // Nothing newer than what the member holds of the other member:
    // the same generation, the same revision.
    peer.start(cards_request_at_generation(room_id, vec![(other_id, 1, 4)]))
        .await;
    let greeted = peer
        .next_frame(LIVE_BOUND, |kind| carried_name(kind, owner_id))
        .await;
    assert_eq!(greeted.as_deref(), Some("Owner"), "the greeting");
    let leaked = peer
        .next_frame(Duration::from_secs(3), |kind| carried_name(kind, other_id))
        .await;
    assert_eq!(leaked, None, "a card no newer than the one held was sent");

    peer.write(cards_request_at_generation(
        room_id,
        vec![(owner_id, 1, 0), (other_id, 1, 3)],
    ))
    .await;
    let answered = peer
        .next_frame(LIVE_BOUND, |kind| match kind {
            RoomScopedFrameKind::MemberProfiles { cards, .. } => Some(
                cards
                    .as_slice()
                    .iter()
                    .map(|card| card.unsigned.account_id)
                    .collect::<BTreeSet<AccountId>>(),
            ),
            _ => None,
        })
        .await;
    assert_eq!(
        answered,
        Some(BTreeSet::from([owner_id, other_id])),
        "the newer cards held, the answerer's own included"
    );

    peer.stop().await;
    from_other.stop().await;
}

/// P-PRESENCE-SCALE section 3 (FRZ-4b): a card under a newer manifest
/// generation wins even over a much higher revision the asker holds of an
/// older generation.
#[tokio::test(start_paused = true)]
async fn a_peer_holding_a_higher_revision_of_an_older_generation_is_sent_the_newer_card() {
    let owner = TestAccount::create("ps3-generation-owner", "Owner").await;
    let member = TestAccount::create("ps3-generation-member", "Member").await;
    let other = TestAccount::create("ps3-generation-other", "Other").await;
    let room_id = space_with_members(&owner, &[&member, &other], 1_000);
    let other_id = other.account_id();

    let network = MemoryNetwork::new();
    let mut from_other = ManualPeer::connect(&network, &other, &owner, room_id, (92, 93)).await;
    from_other
        .start(member_profiles(
            room_id,
            vec![signed_card(&other, room_id, 4, "Other")],
        ))
        .await;
    assert!(
        eventually(LIVE_BOUND, || stores_card_of(&owner, room_id, other_id)).await,
        "the other member's card was never stored"
    );

    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (94, 95)).await;
    // Generation 0 is older than the held card's; the revision alone is far
    // higher. The generation decides first, so the card is still sent.
    peer.start(cards_request(room_id, vec![(other_id, u64::MAX)]))
        .await;
    let answer = peer
        .next_frame(LIVE_BOUND, |kind| carried_name(kind, other_id))
        .await;
    assert_eq!(answer.as_deref(), Some("Other"));

    peer.stop().await;
    from_other.stop().await;
}

/// P-PRESENCE-SCALE section 3: the member list asks the Space's sessions for
/// the cards of the rows it shows, naming the revision held, and does not
/// ask for the same account again within a minute.
#[tokio::test(start_paused = true)]
async fn the_rows_on_screen_ask_for_their_cards_once_a_minute() {
    let owner = TestAccount::create("ps3-rows-owner", "Owner").await;
    let member = TestAccount::create("ps3-rows-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let member_id = member.account_id();

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (90, 91)).await;
    peer.start(cards_request(room_id, vec![(owner.account_id(), 0)]))
        .await;
    settle().await;
    let asked = |kind: &RoomScopedFrameKind| match kind {
        RoomScopedFrameKind::MemberCardsRequest { wanted, .. } => Some(wanted.as_slice().to_vec()),
        _ => None,
    };
    let greeted = peer.next_frame(LIVE_BOUND, asked).await;
    assert_eq!(
        greeted,
        Some(vec![RoomScopedWantedCard {
            account_id: member_id,
            held_manifest_generation: 0,
            held_revision: 0,
            held_invite_sealed_at_ms: 0,
        }]),
        "the greeting asks for the peer's own card"
    );
    let rooms = owner.app.scoped_rooms();
    rooms
        .request_member_cards(room_id, &[member_id, owner.account_id()])
        .expect("ask for the rows' cards");
    let wanted = peer.next_frame(LIVE_BOUND, asked).await;
    assert_eq!(
        wanted,
        Some(vec![RoomScopedWantedCard {
            account_id: member_id,
            held_manifest_generation: 0,
            held_revision: 0,
            held_invite_sealed_at_ms: 0,
        }]),
        "the member's card, never the local account's own"
    );
    rooms
        .request_member_cards(room_id, &[member_id])
        .expect("ask again");
    let again = peer.next_frame(Duration::from_secs(3), asked).await;
    assert_eq!(again, None, "asked again within the minute");

    peer.stop().await;
}

/// Installs a current local HubCard for `account`, whose vault opens with
/// `password`, so its device has a friend invite to hand out.
async fn install_local_card(account: &TestAccount, password: &str) {
    let node = account
        .app
        .unlock_local_device_password(&VaultPassword::new(password), 1)
        .expect("unlock device")
        .bind(EndpointMode::LocalOnly)
        .await
        .expect("bind an endpoint");
    let root = account
        .app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account.account_id(), hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(password),
            system_now_ms(),
        )
        .unwrap();
    let mnemonic = hub_crypto::AccountMnemonic::import(&root.backup_words()).unwrap();
    let authority = account
        .app
        .current_manifest_authority(account.account_id())
        .unwrap();
    crate::friend_test_support::install_local(
        &account.app,
        &mnemonic,
        node.signing_device(),
        authority.operations(),
    );
    let card = node
        .prepare_local_hub_card(&account.app, system_now_ms())
        .expect("install the local card");
    crate::friend_test_support::publish_own_discovery(
        account.app.store(),
        node.signing_device(),
        card.card(),
        system_now_ms(),
    );
    node.shutdown().await;
}

/// The system clock, which the local card and the member invite read.
fn system_now_ms() -> u64 {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock after the epoch");
    u64::try_from(elapsed.as_millis()).expect("milliseconds in range")
}

/// R-FRIEND-1: a member asks another for its friend invite over their
/// session, and the other's device hands it out only while its account lets
/// members of Spaces it shares send it requests; with only "people who have
/// my code" on it refuses, and a request from the member would be refused
/// too, since a co-member's request is the Spaces source whatever it
/// carried. It never hands its own account or a stranger anything.
#[tokio::test(start_paused = true)]
async fn a_member_hands_its_friend_invite_only_while_spaces_may_send() {
    let owner = TestAccount::create("rf1-invite-owner", "Owner").await;
    let joiner = TestAccount::create("rf1-invite-joiner", "Joiner").await;
    install_local_card(&owner, "rf1-invite-owner").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);
    let (owner_id, joiner_id) = (owner.account_id(), joiner.account_id());

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (84, 85)).await;
    let requester = joiner_session.member_invite_requester();
    let bytes = requester
        .request(Duration::from_secs(15))
        .await
        .expect("the owner's device hands out its invite");
    let discovery =
        decode_canonical_body::<hub_core::mailbox::request::FriendDiscovery>(bytes.as_slice())
            .expect("current discovery");
    let invite = FriendInvite::new(&discovery).expect("a friend invite");
    assert_eq!(invite.discovery().unwrap().account_id, owner_id);

    let code_only = FriendRequestSources {
        with_code: true,
        from_spaces: false,
    };
    owner
        .app
        .set_friend_request_sources(code_only)
        .expect("keep the setting");
    assert_eq!(
        requester.request(Duration::from_secs(15)).await,
        Err(sync::ScopedMemberInviteError::Refused),
        "code only hands a member no invite"
    );
    let now_ms = system_now_ms();
    assert!(
        owner.app.scoped_rooms().shares_space_with_room(
            owner_id,
            joiner_id,
            &BTreeSet::new(),
            now_ms
        ),
        "the joiner is a co-member"
    );
    assert_eq!(code_only.verdict(true, 0), SourceVerdict::Refuse);
    assert_eq!(code_only.verdict(false, 0), SourceVerdict::Admit);

    owner
        .app
        .set_friend_request_sources(FriendRequestSources::default())
        .expect("keep the setting");
    let rooms = owner.app.scoped_rooms();
    let device = &owner.device;
    let invite_for = |peer| rooms.member_invite_for(room_id, peer, device, now_ms);
    assert!(invite_for(joiner_id).is_some());
    assert_eq!(invite_for(owner_id), None, "never to its own account");
    assert_eq!(
        invite_for(AccountId::from_bytes([0x5a; 32])),
        None,
        "never to a non-member"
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

/// P-PRESENCE-SCALE section 3: a member's card names its photo by hash, and
/// a peer's member list states it without holding it. The member's own
/// device keeps the photo and grants a permit for it to a current member
/// alone; a peer that has not fetched it reads it as not downloaded, and
/// the member reads its own.
#[tokio::test]
async fn a_member_s_photo_is_named_by_hash_and_served_to_members_only() {
    let owner = TestAccount::create("ps3-photo-owner", "Owner").await;
    let joiner = TestAccount::create("ps3-photo-joiner", "Joiner").await;
    let room_id = space_with_members(&owner, &[&joiner], 1_000);
    let (owner_id, joiner_id) = (owner.account_id(), joiner.account_id());
    joiner.set_profile("Joiner", ProfileAvatarUpdate::Set(photo(7)), 3_000);
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    let revision = joiner.profile_revision();
    let named = MemberPhoto::of(photo(7).as_slice()).expect("a small photo");
    let card = signed_photo_card(&joiner, room_id, revision, "Joiner", Some(named));
    owner
        .app
        .store()
        .put_room_scoped_member_profile(&card)
        .expect("store the joiner's card");

    assert_eq!(
        photo_mark_of(&owner, room_id, joiner_id),
        Some((true, Some(revision))),
        "the owner's list states the photo"
    );
    assert_eq!(
        photo_mark_of(&joiner, room_id, joiner_id),
        Some((true, Some(revision))),
        "the joiner's own row states its own profile"
    );
    let reference = owner
        .app
        .scoped_rooms()
        .member_photo_reference(room_id, joiner_id)
        .expect("read the photo")
        .expect("the card names a photo");
    assert_eq!(reference.photo, named);
    assert!(!reference.available);
    let owner_blobs = FilesystemBlobStore::load(owner._dir.path().join("blobs"))
        .await
        .expect("load the owner's blob store");
    let read = owner
        .app
        .scoped_rooms()
        .member_photo(&owner_blobs, room_id, joiner_id)
        .await
        .expect("read the photo");
    assert_eq!(read, ScopedMemberPhoto::NotDownloaded);

    let joiner_blobs = FilesystemBlobStore::load(joiner._dir.path().join("blobs"))
        .await
        .expect("load the joiner's blob store");
    member_profiles::custody_own_member_photo(&joiner.app, &joiner_blobs)
        .await
        .expect("keep the joiner's photo");
    let permit = |peer: AccountId| {
        joiner
            .app
            .scoped_rooms()
            .resolve_scoped_attachment_permit(room_id, peer, reference.origin_operation_id(), None)
            .expect("decide a permit")
    };
    assert!(
        matches!(
            permit(owner_id),
            ScopedAttachmentPermitOutcome::Granted { content_id, .. }
                if content_id == reference.content_id
        ),
        "a member is granted the photo"
    );
    let stranger = AccountId::from_bytes([0x77; 32]);
    assert!(
        matches!(permit(stranger), ScopedAttachmentPermitOutcome::Refused(_)),
        "an account that is no member is refused"
    );
    let own = joiner
        .app
        .scoped_rooms()
        .member_photo(&joiner_blobs, room_id, joiner_id)
        .await
        .expect("read the joiner's own photo");
    assert_eq!(own, ScopedMemberPhoto::Photo(photo(7)));

    owner_blobs
        .shutdown()
        .await
        .expect("close the owner's blobs");
    joiner_blobs
        .shutdown()
        .await
        .expect("close the joiner's blobs");
}

/// Test 0.0.1 #27: keeping the local account's photo names its pin, which
/// wakes content reconciliation; that records a held blob with no owner as an
/// unowned orphan, under the physical-blob barrier and with its own clock.
/// The hook does that between the import and the owner's commit whenever the
/// barrier is free, as the worker does, stamped later than the keep's clock.
/// The keep holds the barrier there, so the worker waits and the photo is
/// kept at once. Without the barrier the orphan lands first and the owner is
/// refused as a time regression.
#[tokio::test]
async fn keeping_the_own_photo_waits_out_reconciliation() {
    let member = TestAccount::create("t27-photo-race", "Member").await;
    member.set_profile("Member", ProfileAvatarUpdate::Set(photo(41)), 3_000);
    let blobs = FilesystemBlobStore::load(member._dir.path().join("blobs"))
        .await
        .expect("load the member's blob store");
    let later = voice_presence::presence_now_ms().expect("read the clock") + 3_600_000;
    let (_hook, ran) = crate::custody_hook::reconciliation_admits_at(later);

    member_profiles::custody_own_member_photo(&member.app, &blobs)
        .await
        .expect("keep the member's photo");

    assert!(ran.get(), "the custody hook ran");
    let kept = MemberPhoto::of(photo(41).as_slice()).expect("a small photo");
    let owners = member
        .app
        .store()
        .physical_blobs()
        .owners(
            hub_store::PhysicalBlobKey::from_bytes(*kept.hash.as_bytes()),
            1,
        )
        .expect("read the photo's owners");
    assert_eq!(owners.len(), 1, "the photo has its owner");
    blobs.shutdown().await.expect("close the member's blobs");
}

#[tokio::test(start_paused = true)]
async fn a_pending_profile_photo_is_advertised_by_a_real_session_without_a_revision_change() {
    let owner = TestAccount::create("al6-pending-owner", "Owner").await;
    let member = TestAccount::create("al6-pending-member", "Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let owner_id = owner.account_id();
    let image = photo(37);
    owner.set_profile("Owner", ProfileAvatarUpdate::Set(image.clone()), 3_000);
    owner
        .app
        .scoped_rooms()
        .announce_member_profile(&owner.device);
    let reference = owner
        .app
        .profile_avatar_reference(owner_id)
        .expect("read the signed photo reference")
        .expect("the profile names a photo");
    let before = owner
        .app
        .rebuild_account_view(owner_id)
        .expect("rebuild owner view")
        .snapshot
        .id_body
        .profile
        .expect("owner profile");
    let canonical_before = postcard::to_allocvec(&before).expect("encode frozen profile view");
    let hash_hex = blake3::Hash::from(*reference.hash.as_bytes())
        .to_hex()
        .to_string();
    let photo_path =
        crate::profile_photo::photo_owner_directory(&owner.app, owner_id).join(&hash_hex);
    let owned_root = std::fs::canonicalize(owner._dir.path()).expect("resolve owned test root");
    let canonical_photo = std::fs::canonicalize(&photo_path).expect("resolve owned photo fixture");
    assert!(
        canonical_photo.starts_with(&owned_root),
        "move only this owned test fixture"
    );
    let retained_path = photo_path.with_extension("retained-test-photo");
    std::fs::rename(&photo_path, &retained_path)
        .expect("retain photo outside the active hash path");
    // Own photos now remain available through verified staging twins as well. Retain
    // those outside the lookup prefix so this fixture truly has no available photo bytes.
    let staging_prefix = format!("{hash_hex}.staging-");
    for entry in std::fs::read_dir(photo_path.parent().unwrap()).unwrap() {
        let entry = entry.unwrap();
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(&staging_prefix)
        {
            let source = std::fs::canonicalize(entry.path()).unwrap();
            assert!(source.starts_with(&owned_root));
            let target = entry.path().with_file_name(format!(
                "retained-test-{}",
                entry.file_name().to_string_lossy()
            ));
            std::fs::rename(source, target)
                .expect("retain this owned staging fixture outside lookup");
        }
    }
    assert!(matches!(
        owner.app.profile_avatar(owner_id),
        Err(crate::ProfileAvatarError::PhotoPending)
    ));
    let (_, mark) = member_profiles::member_name(&owner.app, room_id, owner_id, owner_id)
        .expect("a pending photo still has a member profile");
    assert!(mark.has_avatar);
    assert_eq!(mark.profile_revision, before.revision);

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (112, 113)).await;
    peer.start(member_profiles(
        room_id,
        vec![signed_card(
            &member,
            room_id,
            member.profile_revision(),
            "Member",
        )],
    ))
    .await;
    let carried_card = |kind: &RoomScopedFrameKind| {
        let RoomScopedFrameKind::MemberProfiles { cards, .. } = kind else {
            return None;
        };
        cards
            .as_slice()
            .iter()
            .find(|card| card.unsigned.account_id == owner_id)
            .cloned()
    };
    let advertised = peer
        .next_frame(LIVE_BOUND, carried_card)
        .await
        .expect("the live session advertises its owner despite missing photo bytes");
    let named = MemberPhoto {
        hash: hub_core::ids::CiphertextBlobHash::from_bytes(reference.hash.into_bytes()),
        bytes: u32::try_from(reference.bytes).expect("bounded photo length"),
    };
    assert_eq!(advertised.unsigned.ext.photo, Some(named));
    assert_eq!(advertised.unsigned.profile_revision, before.revision);
    let authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("owner authority");
    hub_crypto::verify_room_member_profile_card(&advertised, authority.current_manifest())
        .expect("the actually carried member card has a valid signature");

    // This is the same verified custody step used when the separately fetched blob arrives.
    assert_eq!(
        crate::profile_photo::store_photo(&owner.app, owner_id, &image)
            .expect("keep the fetched photo"),
        reference
    );
    assert!(
        retained_path.exists(),
        "the historical fixture photo was never deleted"
    );
    assert_eq!(
        owner
            .app
            .profile_avatar(owner_id)
            .expect("read hydrated photo"),
        Some(image)
    );
    let after = owner
        .app
        .rebuild_account_view(owner_id)
        .expect("rebuild hydrated owner view")
        .snapshot
        .id_body
        .profile
        .expect("owner profile after photo arrival");
    assert_eq!(
        postcard::to_allocvec(&after).expect("encode hydrated profile view"),
        canonical_before
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    owner
        .app
        .scoped_rooms()
        .announce_member_profile(&owner.device);
    let hydrated = peer
        .next_frame(LIVE_BOUND, carried_card)
        .await
        .expect("the live session advertises its hydrated photo without a rename");
    assert_eq!(
        hydrated.unsigned.profile_revision,
        advertised.unsigned.profile_revision
    );
    assert_eq!(hydrated.unsigned.ext.photo, advertised.unsigned.ext.photo);
    peer.stop().await;
}

/// A bot's slash commands (docs/design/bot-accounts.md, "Commands") travel with its card by
/// reference: once the joiner publishes a list, the owner's list of members names it, reads
/// it as not downloaded until it fetches it, and the joiner's device serves it to a member and
/// to no one else; the joiner reads its own. Withdrawing the list clears the reference.
#[tokio::test(start_paused = true)]
async fn a_bot_s_command_list_travels_by_reference_and_is_served_to_members() {
    use hub_core::{
        bot_commands::{
            BotCommand, BotCommandExt, BotCommandList, BotCommandListExt, BotCommandName,
        },
        bounded::{BoundedString, BoundedVec},
    };

    let owner = TestAccount::create("bot-commands-owner", "Owner").await;
    let joiner = TestAccount::create("bot-commands-joiner", "Helper").await;
    let (room_id, ticket) = space_inviting(&owner, &joiner);
    let (owner_id, joiner_id) = (owner.account_id(), joiner.account_id());
    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (76, 77)).await;
    let named = || name_of(&owner, room_id, joiner_id).as_deref() == Some("Helper");
    assert!(
        eventually(LIVE_BOUND, named).await,
        "the owner never named the joiner"
    );

    let list = BotCommandList {
        version: WireVersion::new(),
        commands: BoundedVec::new(vec![BotCommand {
            name: BotCommandName::new("ping").expect("a name"),
            description: BoundedString::new("Answers pong".to_owned()).expect("a description"),
            options: BoundedVec::default(),
            ext: BotCommandExt::default(),
        }])
        .expect("one command"),
        ext: BotCommandListExt::default(),
    };
    let (_, reference) = list.reference().expect("encode the list");
    joiner
        .app
        .profile_authoring()
        .set_bot_commands(&joiner.device, Some(&list), 3_000)
        .expect("publish the commands");
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    let referenced = || {
        owner
            .app
            .scoped_rooms()
            .bot_commands_reference(room_id, joiner_id)
            .ok()
            .flatten()
            .map(|held| held.commands)
            == Some(reference)
    };
    assert!(
        eventually(LIVE_BOUND, referenced).await,
        "the owner never saw the joiner's command list reference"
    );

    let owner_blobs = FilesystemBlobStore::load(owner._dir.path().join("blobs"))
        .await
        .expect("load the owner's blob store");
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .bot_commands(&owner_blobs, room_id, joiner_id)
            .await
            .expect("read the commands"),
        super::ScopedBotCommands::NotDownloaded
    );
    let joiner_blobs = FilesystemBlobStore::load(joiner._dir.path().join("blobs"))
        .await
        .expect("load the joiner's blob store");
    super::custody_own_bot_commands(&joiner.app, &joiner_blobs)
        .await
        .expect("keep the joiner's list");
    let held = joiner
        .app
        .scoped_rooms()
        .bot_commands_reference(room_id, joiner_id)
        .expect("read the own reference")
        .expect("the joiner names a list");
    assert!(held.available, "the joiner's device holds its list");
    let permit = |peer: AccountId| {
        joiner
            .app
            .scoped_rooms()
            .resolve_scoped_attachment_permit(room_id, peer, held.origin_operation_id(), None)
            .expect("decide a permit")
    };
    assert!(
        matches!(
            permit(owner_id),
            ScopedAttachmentPermitOutcome::Granted { content_id, .. }
                if content_id == held.content_id
        ),
        "a member is granted the list"
    );
    assert!(
        matches!(
            permit(AccountId::from_bytes([0x77; 32])),
            ScopedAttachmentPermitOutcome::Refused(_)
        ),
        "an account that is no member is refused"
    );
    assert_eq!(
        joiner
            .app
            .scoped_rooms()
            .bot_commands(&joiner_blobs, room_id, joiner_id)
            .await
            .expect("read the own list"),
        super::ScopedBotCommands::List(list)
    );

    joiner
        .app
        .profile_authoring()
        .set_bot_commands(&joiner.device, None, 4_000)
        .expect("withdraw the commands");
    joiner
        .app
        .scoped_rooms()
        .announce_member_profile(&joiner.device);
    let cleared = || {
        owner
            .app
            .scoped_rooms()
            .bot_commands_reference(room_id, joiner_id)
            .ok()
            .flatten()
            .is_none()
    };
    assert!(
        eventually(LIVE_BOUND, cleared).await,
        "the owner kept a withdrawn command list"
    );

    owner_blobs
        .shutdown()
        .await
        .expect("close the owner's blobs");
    joiner_blobs
        .shutdown()
        .await
        .expect("close the joiner's blobs");
    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

/// External findings 5, B14: a Space's views show member names masked by its word filter --
/// the member list and every name a lookup hands out, mentions included -- while the signed
/// profile keeps the name as written.
#[tokio::test]
async fn member_names_are_masked_by_the_space_word_filter() {
    use hub_core::{
        bounded::BoundedString,
        room_scoped_control::{RoomWordFilterAction, RoomWordFilterEntry, RoomWordFilterMatch},
    };
    let owner = TestAccount::create("ef5-names-owner", "Salak Owner").await;
    let owner_id = owner.account_id();
    let room_id = space_with_members(&owner, &[], 1_000);
    assert_eq!(
        name_of(&owner, room_id, owner_id).as_deref(),
        Some("Salak Owner")
    );
    let finds = |query: &str| {
        owner
            .app
            .scoped_rooms()
            .search_space_members(room_id, query, None, 10)
            .expect("search the members")
            .members
            .into_iter()
            .map(|member| member.account_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(finds("salak"), [owner_id]);
    let rule = super::word_filter::ScopedWordFilterRule {
        entries: vec![RoomWordFilterEntry {
            text: BoundedString::new("salak".to_owned()).expect("an entry"),
            match_mode: RoomWordFilterMatch::PREFIX,
            action: RoomWordFilterAction::MASK,
        }],
        presets: Vec::new(),
        hold_days: 7,
    };
    owner
        .app
        .scoped_rooms()
        .set_word_filter(&owner.device, room_id, &rule, 2_000)
        .expect("set the word filter");
    assert_eq!(
        name_of(&owner, room_id, owner_id).as_deref(),
        Some("*** Owner")
    );
    // A search finds names as shown: the filtered word finds nobody.
    assert!(finds("salak").is_empty());
    assert_eq!(finds("own"), [owner_id]);
    let state = super::governance::state(&owner.app, room_id).unwrap();
    assert_eq!(
        super::member_profiles::member_display_name(
            &owner.app, room_id, &state, owner_id, owner_id
        )
        .as_deref(),
        Some("*** Owner")
    );
    assert_eq!(
        super::member_profiles::local_member_name(&owner.app, owner_id).as_deref(),
        Some("Salak Owner"),
        "the profile itself keeps its name"
    );
}

/// External findings 5, B14: another member's name, held from its card, shows masked by the
/// Space's word filter in the member list and every name lookup, and a search for the filtered
/// word never finds that member.
#[tokio::test(start_paused = true)]
async fn another_members_filtered_name_is_masked_and_never_found_by_the_word() {
    use hub_core::{
        bounded::BoundedString,
        room_scoped_control::{RoomWordFilterAction, RoomWordFilterEntry, RoomWordFilterMatch},
    };
    let owner = TestAccount::create("ef5-names-other-owner", "Owner").await;
    let member = TestAccount::create("ef5-names-other-member", "Salak Member").await;
    let room_id = space_with_members(&owner, &[&member], 1_000);
    let (owner_id, member_id) = (owner.account_id(), member.account_id());
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (76, 77)).await;
    peer.start(member_profiles(
        room_id,
        vec![signed_card(&member, room_id, 7, "Salak Member")],
    ))
    .await;
    let taken = || name_of(&owner, room_id, member_id).as_deref() == Some("Salak Member");
    assert!(
        eventually(LIVE_BOUND, taken).await,
        "the member's card is taken"
    );
    let finds = |query: &str| {
        owner
            .app
            .scoped_rooms()
            .search_space_members(room_id, query, None, 10)
            .expect("search the members")
            .members
            .into_iter()
            .map(|listed| listed.account_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(finds("salak"), [member_id], "found before the filter");

    let rule = super::word_filter::ScopedWordFilterRule {
        entries: vec![RoomWordFilterEntry {
            text: BoundedString::new("salak".to_owned()).expect("an entry"),
            match_mode: RoomWordFilterMatch::PREFIX,
            action: RoomWordFilterAction::HOLD,
        }],
        presets: Vec::new(),
        hold_days: 7,
    };
    owner
        .app
        .scoped_rooms()
        .set_word_filter(&owner.device, room_id, &rule, 2_000)
        .expect("set the word filter");
    assert_eq!(
        name_of(&owner, room_id, member_id).as_deref(),
        Some("*** Member")
    );
    let state = super::governance::state(&owner.app, room_id).unwrap();
    let names = super::member_profiles::member_display_names(
        &owner.app,
        room_id,
        &state,
        owner_id,
        [member_id],
    );
    assert_eq!(
        names.get(&member_id).map(String::as_str),
        Some("*** Member")
    );
    assert!(finds("salak").is_empty(), "the filtered word finds nobody");
    assert_eq!(finds("memb"), [member_id]);

    peer.stop().await;
}
