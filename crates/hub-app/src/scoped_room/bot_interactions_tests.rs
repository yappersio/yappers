//! Bot interactions (`super::bot_interactions`): every check below the bot's script, each with a
//! hostile frame, and the whole path between two real devices. In the hand-driven tests the
//! Space's owner is the bot and runs its real session; the member's side writes frames by hand.

use std::{sync::Arc, time::Duration};

use hub_core::{
    bot_host_value::HostValue,
    bot_interaction::{
        BotCallId, BotInteraction, BotInteractionTarget, BotInteractionUnsigned, BotReplyBody,
        BotReplyError,
    },
    bot_messages::{
        BotButton, BotButtonExt, BotButtonStyle, BotComponentRow, BotComponentRowExt, BotEmbed,
        BotEmbedExt, BotSelect, BotSelectExt, BotSelectOption,
    },
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    content::ContentFileName,
    domain::ProfileDisplayName,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    message::MessageType,
    room_scope::derive_room_scope_id,
    room_scoped_session::{ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame, RoomScopedFrameKind},
    webxdc::{WebxdcInstanceId, app_bundle_hash},
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener, ScopedSendStream,
    read_frame_generic, write_frame_generic,
};
use hub_store::LocalIdentity;
use tokio::sync::{broadcast, mpsc};

use crate::{HubApp, InitialVaultProtector, ProfileAvatarUpdate, ProfileUpdate};

use super::{
    BotHostDeclarations, BotInteractionEvent, BotInteractionEventKind, BotInteractionOutcome,
    BotReplyAnswer, EstablishedScopedSession, HostValueKind, ScopedBotRich,
    ScopedOutgoingAttachment, ScopedRoomError, YappMethodRule, YappParamSpec, authoring,
    scoped_session_accept, scoped_session_initiate, sync, voice_presence,
};

const LIVE_BOUND: Duration = Duration::from_secs(10);
const FRAME_BOUND: Duration = Duration::from_secs(900);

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
        app.profile_authoring()
            .set(
                &device,
                ProfileUpdate {
                    display_name: ProfileDisplayName::new(name.to_owned()).expect("a name"),
                    about: None,
                    status: None,
                    avatar: ProfileAvatarUpdate::Keep,
                    banner: crate::ProfileBannerUpdate::Keep,
                    automated: None,
                },
                500,
            )
            .expect("set the profile");
        Self {
            _dir: dir,
            app,
            identity,
            device,
        }
    }

    /// Declares this account a bot.
    fn become_bot(&self) {
        self.app
            .profile_authoring()
            .set_automated_account(&self.device, true, 600)
            .expect("declare the account a bot");
        self.app
            .scoped_rooms()
            .announce_member_profile(&self.device);
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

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

fn invite_and_join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, base_ms: u64) {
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
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op], Vec::new())
        .expect("owner imports acceptance");
}

/// A Space `owner` creates with `members` admitted, each pair holding the other's authority.
fn space_with_members(owner: &TestAccount, members: &[&TestAccount], base_ms: u64) -> RoomId {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() != b.account_id() {
                a.app.scoped_rooms().register_account_authority(
                    b.app
                        .scoped_rooms()
                        .local_account_authority(room_id)
                        .expect("peer local authority"),
                );
            }
        }
    }
    let mut step_ms = base_ms + 100;
    for member in members {
        invite_and_join(owner, member, room_id, step_ms);
        step_ms += 100;
    }
    room_id
}

/// A member's side of a session with the owner (the bot), driven by hand.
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
    ) -> Self {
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
        let (send, mut recv) = member_link.open_bi().await.expect("open the sync stream");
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
        let mut peer = Self {
            _link: member_link,
            send,
            frames,
            owner_session,
        };
        peer.write(RoomScopedFrameKind::PresenceRequest {
            topic: space_topic(room_id),
            with_last_seen: false,
            after: None,
        })
        .await;
        let started = peer
            .next_frame(LIVE_BOUND, |kind| {
                matches!(kind, RoomScopedFrameKind::Heads { .. }).then_some(())
            })
            .await;
        assert!(started.is_some(), "the owner's session never started");
        peer
    }

    async fn write(&mut self, kind: RoomScopedFrameKind) {
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind,
        };
        let body = encode_canonical_body(&frame).expect("encode a frame");
        write_frame_generic(&mut self.send, MessageType::RoomScoped, &body, LIVE_BOUND)
            .await
            .expect("write a frame");
    }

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

    /// The reply the bot sends for `call_id` within `within`.
    async fn reply(&mut self, call_id: BotCallId, within: Duration) -> Option<BotReplyBody> {
        self.next_frame(within, |kind| match kind {
            RoomScopedFrameKind::BotInteractionReply(reply) if reply.call_id == call_id => {
                Some(reply.body.clone())
            }
            _ => None,
        })
        .await
    }

    async fn stop(self) {
        let _ = self.owner_session.stop().await;
    }
}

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

fn now_ms() -> u64 {
    voice_presence::presence_now_ms().expect("the presence clock is available")
}

fn space_topic(room_id: RoomId) -> RoomScopeId {
    derive_room_scope_id(&authoring::space_scope(room_id)).expect("derive the Space's topic")
}

fn text<const N: usize>(value: &str) -> BoundedString<N> {
    BoundedString::new(value.to_owned()).unwrap()
}

fn button(label: &str, id: &str) -> BotButton {
    BotButton {
        style: BotButtonStyle::PRIMARY,
        label: text(label),
        custom_id: Some(text(id)),
        url: None,
        disabled: false,
        ext: BotButtonExt::default(),
    }
}

/// A poll card: one embed, a row of two buttons and a disabled one, and a select menu.
fn poll_rich(title: &str) -> ScopedBotRich {
    let mut closed = button("Closed", "vote:closed");
    closed.disabled = true;
    ScopedBotRich {
        embeds: Some(
            BoundedVec::new(vec![BotEmbed {
                title: Some(text(title)),
                description: Some(text("Pick one")),
                url: None,
                color: None,
                fields: BoundedVec::default(),
                footer: None,
                thumbnail: None,
                timestamp_ms: None,
                ext: BotEmbedExt::default(),
            }])
            .unwrap(),
        ),
        components: Some(
            BoundedVec::new(vec![
                BotComponentRow {
                    buttons: BoundedVec::new(vec![
                        button("Yes", "vote:yes"),
                        button("No", "vote:no"),
                        closed,
                        button("Undeclared", "other:x"),
                    ])
                    .unwrap(),
                    select: None,
                    ext: BotComponentRowExt::default(),
                },
                BotComponentRow {
                    buttons: BoundedVec::default(),
                    select: Some(BotSelect {
                        custom_id: text("vote:pick"),
                        placeholder: None,
                        options: BoundedVec::new(
                            ["a", "b", "c"]
                                .into_iter()
                                .map(|value| BotSelectOption {
                                    label: text(value),
                                    value: text(value),
                                    description: None,
                                })
                                .collect(),
                        )
                        .unwrap(),
                        min: 1,
                        max: 2,
                        disabled: false,
                        ext: BotSelectExt::default(),
                    }),
                    ext: BotComponentRowExt::default(),
                },
            ])
            .unwrap(),
        ),
    }
}

/// The owner, a bot, posts a Yapp in `channel_id`; returns the message's create and instance.
async fn post_app(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) -> (RoomOperationId, WebxdcInstanceId, [u8; 32]) {
    let bytes = b"PK a scoreboard Yapp".to_vec();
    let dir = tempfile::tempdir().expect("create blob directory");
    let blobs = hub_net::FilesystemBlobStore::load(dir.path().join("blobs"))
        .await
        .expect("load blob store");
    let source = dir.path().join("score.xdc");
    std::fs::write(&source, &bytes).expect("write bundle");
    let mut staged = author
        .app
        .scoped_rooms()
        .stage_attachments(
            &author.device,
            &blobs,
            room_id,
            channel_id,
            vec![ScopedOutgoingAttachment {
                source_path: source,
                file_name: ContentFileName::new("score.xdc".to_owned()).unwrap(),
                media_type: hub_core::wire::ContentType::new("application/zip".to_owned()).unwrap(),
            }],
            now_ms,
            None,
        )
        .await
        .expect("stage the bundle");
    let app = staged
        .start_app("Score", None, app_bundle_hash(&bytes))
        .expect("the message starts a Yapp");
    let create = author
        .app
        .scoped_rooms()
        .commit_staged_attachments(&author.device, &mut staged, "", &[], None, now_ms + 1)
        .expect("post the bundle")
        .operation_id;
    (create, app.instance, app.salt)
}

/// A bot Space: the owner is the bot, `members` its members, a channel "general" with one poll
/// card and one Yapp the bot posted, its surface declared and a script listening.
struct BotSpace {
    room_id: RoomId,
    channel_id: RoomChannelId,
    card: RoomOperationId,
    app_message: RoomOperationId,
    instance: WebxdcInstanceId,
    salt: [u8; 32],
    script: broadcast::Receiver<BotInteractionEvent>,
}

async fn bot_space(bot: &TestAccount, members: &[&TestAccount]) -> BotSpace {
    bot.become_bot();
    let room_id = space_with_members(bot, members, 1_000);
    let rooms = bot.app.scoped_rooms();
    let channel_id = rooms
        .create_channel(&bot.device, room_id, "general", 1_500)
        .expect("create a text channel");
    let card = rooms
        .send_bot_message(
            &bot.device,
            room_id,
            channel_id,
            None,
            None,
            "Poll: pick one",
            poll_rich("Poll"),
            now_ms(),
        )
        .expect("the bot posts its card")
        .operation_id;
    let (app_message, instance, salt) = post_app(bot, room_id, channel_id, now_ms()).await;
    let mut methods = std::collections::BTreeMap::new();
    methods.insert("score.get".to_owned(), YappMethodRule::default());
    methods.insert(
        "score.set".to_owned(),
        YappMethodRule {
            roles: vec![RoomOperationId::from_bytes([0x77; 32])],
            ..YappMethodRule::default()
        },
    );
    methods.insert(
        "score.add".to_owned(),
        YappMethodRule {
            roles: Vec::new(),
            params: Some(YappParamSpec {
                fields: [("points".to_owned(), (HostValueKind::Integer, true))]
                    .into_iter()
                    .collect(),
                allow_other_keys: false,
            }),
            ..YappMethodRule::default()
        },
    );
    methods.insert(
        "daily.claim".to_owned(),
        YappMethodRule {
            cooldown_ms: 60_000,
            ..YappMethodRule::default()
        },
    );
    rooms.declare_bot_host(BotHostDeclarations {
        custom_id_prefixes: vec!["vote:".to_owned()],
        yapp_methods: [(instance, methods)].into_iter().collect(),
    });
    BotSpace {
        room_id,
        channel_id,
        card,
        app_message,
        instance,
        salt,
        script: rooms.bot_interaction_events(),
    }
}

/// An interaction of `member` for `bot`, signed by `member`'s device.
fn signed(
    member: &TestAccount,
    bot: &TestAccount,
    space: &BotSpace,
    target: BotInteractionTarget,
    change: impl FnOnce(&mut BotInteractionUnsigned),
) -> BotInteraction {
    let mut call_id = [0_u8; 16];
    call_id[..8].copy_from_slice(&now_ms().to_le_bytes());
    call_id[8..].copy_from_slice(&rand_tail());
    let mut unsigned = BotInteractionUnsigned {
        version: WireVersion::new(),
        room_id: space.room_id,
        channel_id: space.channel_id,
        bot_account_id: bot.account_id(),
        sender_account_id: member.account_id(),
        sender_device_id: member.device.device_id(),
        sender_device_generation: member.device.generation(),
        call_id,
        sent_at_ms: now_ms(),
        target,
        ext: OpaqueExtensions::default(),
    };
    change(&mut unsigned);
    member
        .device
        .sign_bot_interaction(unsigned)
        .expect("sign an interaction")
}

/// A distinct tail for every call id in one test process.
fn rand_tail() -> [u8; 8] {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .to_le_bytes()
}

fn press(space: &BotSpace, custom_id: &str, values: &[&str]) -> BotInteractionTarget {
    BotInteractionTarget::Component {
        message: space.card,
        custom_id: text(custom_id),
        values: BoundedVec::new(values.iter().map(|value| text(value)).collect()).unwrap(),
    }
}

fn call(space: &BotSpace, method: &str, params: Vec<u8>) -> BotInteractionTarget {
    BotInteractionTarget::YappCall {
        message: space.app_message,
        instance: space.instance,
        method: text(method),
        params: BoundedBytes::new(params).unwrap(),
    }
}

fn params(value: &HostValue) -> Vec<u8> {
    value
        .encode(hub_core::bot_interaction::YAPP_PARAMS_BYTES)
        .unwrap()
}

fn null() -> Vec<u8> {
    params(&HostValue::Null)
}

/// The events the script holds now.
fn drain(script: &mut broadcast::Receiver<BotInteractionEvent>) -> Vec<BotInteractionEvent> {
    let mut events = Vec::new();
    while let Ok(event) = script.try_recv() {
        events.push(event);
    }
    events
}

/// Refills the bot's rate buckets, which read the wall clock a paused test does not move.
fn refill(bot: &TestAccount) {
    bot.app
        .scoped_room_runtime
        .bot_interactions()
        .refill_buckets();
}

fn refused(bot: &TestAccount, reason: &str) -> u64 {
    bot.app
        .scoped_rooms()
        .bot_host_status()
        .refused
        .get(reason)
        .copied()
        .unwrap_or(0)
}

/// A press reaches the script with the verified sender, its roles and the channel; the bot
/// answers with an ephemeral message on the same session, and the script's event says who.
#[tokio::test(start_paused = true)]
async fn a_press_reaches_the_script_verified_and_an_ephemeral_reply_reaches_only_the_caller() {
    let bot = TestAccount::create("bi-press-bot", "Bot").await;
    let member = TestAccount::create("bi-press-member", "Member").await;
    let mut space = bot_space(&bot, &[&member]).await;
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &bot, space.room_id).await;

    let interaction = signed(
        &member,
        &bot,
        &space,
        press(&space, "vote:yes", &[]),
        |_| {},
    );
    let call_id = interaction.unsigned.call_id;
    peer.write(RoomScopedFrameKind::BotInteraction(interaction))
        .await;
    let mut seen = Vec::new();
    assert!(
        eventually(LIVE_BOUND, || {
            seen.extend(drain(&mut space.script));
            !seen.is_empty()
        })
        .await,
        "the script never saw the press"
    );
    let event = &seen[0];
    assert_eq!(event.sender, member.account_id());
    assert_eq!(event.sender_device, member.device.device_id());
    assert_eq!(event.channel_id, space.channel_id);
    assert_eq!(event.call_id, call_id);
    assert!(event.roles.is_empty());
    assert_eq!(
        event.kind,
        BotInteractionEventKind::Component {
            message: space.card,
            custom_id: "vote:yes".to_owned(),
            values: Vec::new(),
        }
    );

    bot.app
        .scoped_rooms()
        .reply_bot_interaction(
            space.room_id,
            member.account_id(),
            call_id,
            BotReplyAnswer::Ephemeral {
                text: Some("Only you voted yes".to_owned()),
                embeds: BoundedVec::default(),
            },
        )
        .expect("the bot answers");
    match peer.reply(call_id, LIVE_BOUND).await {
        Some(BotReplyBody::Ephemeral(message)) => {
            assert_eq!(message.text.unwrap().as_str(), "Only you voted yes");
        }
        other => panic!("unexpected reply {other:?}"),
    }
    // Once answered, the call takes no second answer.
    assert!(matches!(
        bot.app.scoped_rooms().reply_bot_interaction(
            space.room_id,
            member.account_id(),
            call_id,
            BotReplyAnswer::Ack
        ),
        Err(ScopedRoomError::BotInteractionGone)
    ));
    // A select choice carries its values; values outside the menu or over its maximum drop.
    let choice = signed(
        &member,
        &bot,
        &space,
        press(&space, "vote:pick", &["a", "c"]),
        |_| {},
    );
    peer.write(RoomScopedFrameKind::BotInteraction(choice))
        .await;
    let mut seen = Vec::new();
    assert!(
        eventually(LIVE_BOUND, || {
            seen.extend(drain(&mut space.script));
            !seen.is_empty()
        })
        .await
    );
    assert!(matches!(
        &seen[0].kind,
        BotInteractionEventKind::Component { values, .. } if values == &["a".to_owned(), "c".to_owned()]
    ));
    for values in [&["z"][..], &["a", "b", "c"], &[]] {
        refill(&bot);
        let wrong = signed(
            &member,
            &bot,
            &space,
            press(&space, "vote:pick", values),
            |_| {},
        );
        peer.write(RoomScopedFrameKind::BotInteraction(wrong)).await;
    }
    assert!(eventually(LIVE_BOUND, || refused(&bot, "no_component") == 3).await);
    assert!(drain(&mut space.script).is_empty());
    peer.stop().await;
}

/// Forged, misdirected, stale, replayed and badly signed interactions are dropped silently,
/// before the script, and counted by reason.
#[tokio::test(start_paused = true)]
async fn forged_stale_replayed_and_misdirected_interactions_never_reach_the_script() {
    let bot = TestAccount::create("bi-forged-bot", "Bot").await;
    let member = TestAccount::create("bi-forged-member", "Member").await;
    let other = TestAccount::create("bi-forged-other", "Other").await;
    let mut space = bot_space(&bot, &[&member, &other]).await;
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &bot, space.room_id).await;
    let yes = || press(&space, "vote:yes", &[]);

    // Another member's identity on this member's session: the session names the sender.
    let forged = signed(&other, &bot, &space, yes(), |_| {});
    peer.write(RoomScopedFrameKind::BotInteraction(forged))
        .await;
    // For another bot, or another Space.
    let elsewhere = signed(&member, &bot, &space, yes(), |body| {
        body.bot_account_id = other.account_id();
    });
    peer.write(RoomScopedFrameKind::BotInteraction(elsewhere))
        .await;
    assert!(eventually(LIVE_BOUND, || refused(&bot, "misdirected") == 2).await);

    // Signed two minutes ago, or a minute and more ahead.
    for skew in [-120_000_i64, 61_000] {
        let stale = signed(&member, &bot, &space, yes(), |body| {
            body.sent_at_ms = now_ms().saturating_add_signed(skew);
        });
        peer.write(RoomScopedFrameKind::BotInteraction(stale)).await;
    }
    assert!(eventually(LIVE_BOUND, || refused(&bot, "stale") == 2).await);

    // A body changed after signing.
    let mut tampered = signed(&member, &bot, &space, yes(), |_| {});
    tampered.unsigned.target = press(&space, "vote:no", &[]);
    peer.write(RoomScopedFrameKind::BotInteraction(tampered))
        .await;
    assert!(eventually(LIVE_BOUND, || refused(&bot, "signature") == 1).await);

    // The same call twice: the second is a replay.
    let once = signed(&member, &bot, &space, yes(), |_| {});
    peer.write(RoomScopedFrameKind::BotInteraction(once.clone()))
        .await;
    peer.write(RoomScopedFrameKind::BotInteraction(once)).await;
    assert!(eventually(LIVE_BOUND, || refused(&bot, "replay") == 1).await);
    let mut delivered = Vec::new();
    assert!(
        eventually(LIVE_BOUND, || {
            delivered.extend(drain(&mut space.script));
            !delivered.is_empty()
        })
        .await
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    delivered.extend(drain(&mut space.script));
    assert_eq!(
        delivered.len(),
        1,
        "only the one honest call reached the script"
    );
    peer.stop().await;
}

/// Confused deputy and declared surface: a component of a message the bot did not author, one
/// the message lacks or holds disabled, drops silently; an undeclared custom id is
/// `unknown_method`; a Yapp call naming a message that does not start the instance drops.
#[tokio::test(start_paused = true)]
async fn only_the_bot_s_own_enabled_declared_components_and_instances_are_served() {
    let bot = TestAccount::create("bi-deputy-bot", "Bot").await;
    let member = TestAccount::create("bi-deputy-member", "Member").await;
    let mut space = bot_space(&bot, &[&member]).await;
    // A message of the member's own, which the bot holds.
    let own = member.app.scoped_rooms().send_text(
        &member.device,
        space.room_id,
        space.channel_id,
        "hi",
        now_ms(),
    );
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &bot, space.room_id).await;

    if let Ok(own) = own {
        let theirs = signed(
            &member,
            &bot,
            &space,
            BotInteractionTarget::Component {
                message: own.operation_id,
                custom_id: text("vote:yes"),
                values: BoundedVec::default(),
            },
            |_| {},
        );
        peer.write(RoomScopedFrameKind::BotInteraction(theirs))
            .await;
    }
    for id in ["vote:closed", "vote:missing"] {
        let absent = signed(&member, &bot, &space, press(&space, id, &[]), |_| {});
        peer.write(RoomScopedFrameKind::BotInteraction(absent))
            .await;
    }
    assert!(eventually(LIVE_BOUND, || refused(&bot, "no_component") == 2).await);

    let undeclared = signed(&member, &bot, &space, press(&space, "other:x", &[]), |_| {});
    let undeclared_id = undeclared.unsigned.call_id;
    peer.write(RoomScopedFrameKind::BotInteraction(undeclared))
        .await;
    assert_eq!(
        peer.reply(undeclared_id, LIVE_BOUND).await,
        Some(BotReplyBody::Error(BotReplyError::UNKNOWN_METHOD))
    );

    // A Yapp call through the poll card, which starts no instance.
    let wrong_message = signed(
        &member,
        &bot,
        &space,
        call(&space, "score.get", null()),
        |body| {
            if let BotInteractionTarget::YappCall { message, .. } = &mut body.target {
                *message = space.card;
            }
        },
    );
    peer.write(RoomScopedFrameKind::BotInteraction(wrong_message))
        .await;
    assert!(eventually(LIVE_BOUND, || refused(&bot, "not_deployer") == 1).await);
    assert!(drain(&mut space.script).is_empty());
    peer.stop().await;
}

/// A Yapp call's checks: an undeclared method is `unknown_method`, a role rule `forbidden`,
/// params that are no canonical value or miss their spec `invalid_params`; a declared call
/// reaches the script with its decoded params and its result goes back to the caller.
#[tokio::test(start_paused = true)]
async fn yapp_calls_are_checked_against_the_declared_surface_and_answered_privately() {
    let bot = TestAccount::create("bi-yapp-bot", "Bot").await;
    let member = TestAccount::create("bi-yapp-member", "Member").await;
    let mut space = bot_space(&bot, &[&member]).await;
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &bot, space.room_id).await;

    let proto = {
        // {"__proto__": null}
        let mut bytes = vec![7, 1, 9];
        bytes.extend_from_slice(b"__proto__");
        bytes.push(0);
        bytes
    };
    let points = |value: HostValue| HostValue::Map(vec![("points".to_owned(), value)]);
    let cases: Vec<(&str, Vec<u8>, BotReplyError)> = vec![
        ("score.nope", null(), BotReplyError::UNKNOWN_METHOD),
        ("score.set", null(), BotReplyError::FORBIDDEN),
        ("score.get", vec![9, 9], BotReplyError::INVALID_PARAMS),
        ("score.get", proto, BotReplyError::INVALID_PARAMS),
        ("score.add", null(), BotReplyError::INVALID_PARAMS),
        (
            "score.add",
            params(&points(HostValue::String("1".to_owned()))),
            BotReplyError::INVALID_PARAMS,
        ),
        (
            "score.add",
            params(&HostValue::Map(vec![
                ("extra".to_owned(), HostValue::Null),
                ("points".to_owned(), HostValue::Integer(1)),
            ])),
            BotReplyError::INVALID_PARAMS,
        ),
    ];
    for (method, bytes, code) in cases {
        let interaction = signed(&member, &bot, &space, call(&space, method, bytes), |_| {});
        let call_id = interaction.unsigned.call_id;
        peer.write(RoomScopedFrameKind::BotInteraction(interaction))
            .await;
        assert_eq!(
            peer.reply(call_id, LIVE_BOUND).await,
            Some(BotReplyBody::Error(code)),
            "{method}"
        );
        refill(&bot);
    }
    assert!(
        drain(&mut space.script).is_empty(),
        "no refused call reached the script"
    );

    let add = signed(
        &member,
        &bot,
        &space,
        call(&space, "score.add", params(&points(HostValue::Integer(3)))),
        |_| {},
    );
    let call_id = add.unsigned.call_id;
    peer.write(RoomScopedFrameKind::BotInteraction(add)).await;
    let mut seen = Vec::new();
    assert!(
        eventually(LIVE_BOUND, || {
            seen.extend(drain(&mut space.script));
            !seen.is_empty()
        })
        .await
    );
    assert_eq!(
        seen[0].kind,
        BotInteractionEventKind::YappCall {
            message: space.app_message,
            instance: space.instance,
            sender_addr: hub_crypto::WebxdcAddressKey::for_instance_salt(&space.salt)
                .account_addr(member.account_id()),
            method: "score.add".to_owned(),
            params: points(HostValue::Integer(3)),
        }
    );
    // A component answer to a Yapp call is refused; the caller hears `internal`.
    assert!(matches!(
        bot.app.scoped_rooms().reply_bot_interaction(
            space.room_id,
            member.account_id(),
            call_id,
            BotReplyAnswer::Ack
        ),
        Err(ScopedRoomError::InvalidBotInteraction)
    ));
    assert_eq!(
        peer.reply(call_id, LIVE_BOUND).await,
        Some(BotReplyBody::Error(BotReplyError::INTERNAL))
    );

    let get = signed(
        &member,
        &bot,
        &space,
        call(&space, "score.get", null()),
        |_| {},
    );
    let call_id = get.unsigned.call_id;
    refill(&bot);
    peer.write(RoomScopedFrameKind::BotInteraction(get)).await;
    assert!(eventually(LIVE_BOUND, || !drain(&mut space.script).is_empty()).await);
    bot.app
        .scoped_rooms()
        .reply_bot_interaction(
            space.room_id,
            member.account_id(),
            call_id,
            BotReplyAnswer::YappResult(HostValue::Integer(42)),
        )
        .expect("the bot answers the call");
    match peer.reply(call_id, LIVE_BOUND).await {
        Some(BotReplyBody::YappResult(bytes)) => assert_eq!(
            HostValue::decode(bytes.as_slice(), 64 * 1024).unwrap(),
            HostValue::Integer(42)
        ),
        other => panic!("unexpected reply {other:?}"),
    }

    // A method with a cooldown: the second claim within it is rate limited before the script.
    let mut claims = Vec::new();
    for _ in 0..2 {
        refill(&bot);
        let claim = signed(
            &member,
            &bot,
            &space,
            call(&space, "daily.claim", null()),
            |_| {},
        );
        claims.push(claim.unsigned.call_id);
        peer.write(RoomScopedFrameKind::BotInteraction(claim)).await;
    }
    assert_eq!(
        peer.reply(claims[1], LIVE_BOUND).await,
        Some(BotReplyBody::Error(BotReplyError::RATE_LIMITED))
    );
    // The status counts each declared method's calls, refusals and rate limits.
    let status = bot.app.scoped_rooms().bot_host_status();
    let counts = |method: &str| status.methods.get(method).copied().unwrap_or_default();
    assert_eq!(counts("daily.claim").calls, 1);
    assert_eq!(counts("daily.claim").rate_limited, 1);
    assert_eq!(counts("score.set").refused, 1);
    assert!(counts("score.add").refused >= 3);
    assert!(counts("score.get").calls >= 1);
    assert!(
        !status.methods.contains_key("score.nope"),
        "undeclared methods are not tabled"
    );
    peer.stop().await;
}

/// The three rate levels: per caller per message (about one a second, a burst of three), per
/// caller per instance, and the bot's global cap, each answered `rate_limited` before the script.
#[tokio::test(start_paused = true)]
async fn interactions_are_rate_limited_at_three_levels_before_the_script() {
    let bot = TestAccount::create("bi-rate-bot", "Bot").await;
    let member = TestAccount::create("bi-rate-member", "Member").await;
    let mut space = bot_space(&bot, &[&member]).await;
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &bot, space.room_id).await;
    // The default bursts, refilled so slowly that a slow machine never earns a token back.
    let slow = |burst: f64| super::bot_interactions::BotRate {
        per_second: 0.000_1,
        burst,
    };
    bot.app
        .scoped_room_runtime
        .bot_interactions()
        .set_target_rates(slow(3.0), slow(10.0));

    let mut ids = Vec::new();
    for _ in 0..5 {
        let interaction = signed(
            &member,
            &bot,
            &space,
            press(&space, "vote:yes", &[]),
            |_| {},
        );
        ids.push(interaction.unsigned.call_id);
        peer.write(RoomScopedFrameKind::BotInteraction(interaction))
            .await;
    }
    for call_id in &ids[3..] {
        assert_eq!(
            peer.reply(*call_id, LIVE_BOUND).await,
            Some(BotReplyBody::Error(BotReplyError::RATE_LIMITED))
        );
    }
    assert!(eventually(LIVE_BOUND, || drain(&mut space.script).len() >= 3).await);

    // Per instance: ten in a burst, the eleventh refused.
    let mut ids = Vec::new();
    for _ in 0..11 {
        let interaction = signed(
            &member,
            &bot,
            &space,
            call(&space, "score.get", null()),
            |_| {},
        );
        ids.push(interaction.unsigned.call_id);
        peer.write(RoomScopedFrameKind::BotInteraction(interaction))
            .await;
    }
    assert_eq!(
        peer.reply(ids[10], LIVE_BOUND).await,
        Some(BotReplyBody::Error(BotReplyError::RATE_LIMITED))
    );

    // The global cap, here two a second for the whole bot.
    bot.app
        .scoped_room_runtime
        .bot_interactions()
        .set_global_rate(super::bot_interactions::BotRate {
            per_second: 0.001,
            burst: 1.0,
        });
    refill(&bot);
    let first = signed(&member, &bot, &space, press(&space, "vote:no", &[]), |_| {});
    let second = signed(
        &member,
        &bot,
        &space,
        press(&space, "vote:pick", &["a"]),
        |_| {},
    );
    let second_id = second.unsigned.call_id;
    peer.write(RoomScopedFrameKind::BotInteraction(first)).await;
    peer.write(RoomScopedFrameKind::BotInteraction(second))
        .await;
    assert_eq!(
        peer.reply(second_id, LIVE_BOUND).await,
        Some(BotReplyBody::Error(BotReplyError::RATE_LIMITED))
    );
    assert!(refused(&bot, "rate_limited") >= 4);
    peer.stop().await;
}

/// Standing: a member in timeout is refused `forbidden`; with no script listening, or a script
/// that does not answer in time, the caller hears `host_unavailable` or `timeout`; a bot that no
/// longer declares itself automated drops every interaction.
#[tokio::test(start_paused = true)]
async fn timed_out_members_absent_or_slow_scripts_and_non_bots_are_refused() {
    let bot = TestAccount::create("bi-standing-bot", "Bot").await;
    let member = TestAccount::create("bi-standing-member", "Member").await;
    let mut space = bot_space(&bot, &[&member]).await;
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &bot, space.room_id).await;

    // A slow script: past its five seconds the host answers `timeout` on its own, with no other
    // traffic to sweep it.
    let slow = signed(
        &member,
        &bot,
        &space,
        press(&space, "vote:yes", &[]),
        |_| {},
    );
    let slow_id = slow.unsigned.call_id;
    peer.write(RoomScopedFrameKind::BotInteraction(slow)).await;
    assert!(eventually(LIVE_BOUND, || !drain(&mut space.script).is_empty()).await);
    assert_eq!(
        peer.reply(slow_id, LIVE_BOUND).await,
        Some(BotReplyBody::Error(BotReplyError::TIMEOUT))
    );
    assert!(matches!(
        bot.app.scoped_rooms().reply_bot_interaction(
            space.room_id,
            member.account_id(),
            slow_id,
            BotReplyAnswer::Ack
        ),
        Err(ScopedRoomError::BotInteractionGone)
    ));

    // No script listening.
    drop(std::mem::replace(
        &mut space.script,
        broadcast::channel(1).1,
    ));
    refill(&bot);
    let unheard = signed(
        &member,
        &bot,
        &space,
        press(&space, "vote:yes", &[]),
        |_| {},
    );
    let unheard_id = unheard.unsigned.call_id;
    peer.write(RoomScopedFrameKind::BotInteraction(unheard))
        .await;
    assert_eq!(
        peer.reply(unheard_id, LIVE_BOUND).await,
        Some(BotReplyBody::Error(BotReplyError::HOST_UNAVAILABLE))
    );
    space.script = bot.app.scoped_rooms().bot_interaction_events();

    // A member in timeout.
    bot.app
        .scoped_rooms()
        .time_out_member(
            &bot.device,
            space.room_id,
            member.account_id(),
            Some(600_000),
            now_ms(),
        )
        .expect("time the member out");
    refill(&bot);
    let muted = signed(&member, &bot, &space, press(&space, "vote:no", &[]), |_| {});
    let muted_id = muted.unsigned.call_id;
    peer.write(RoomScopedFrameKind::BotInteraction(muted)).await;
    assert_eq!(
        peer.reply(muted_id, LIVE_BOUND).await,
        Some(BotReplyBody::Error(BotReplyError::FORBIDDEN))
    );

    // A bot no more.
    bot.app
        .profile_authoring()
        .set_automated_account(&bot.device, false, 700)
        .expect("declare the account a person");
    bot.app.scoped_rooms().announce_member_profile(&bot.device);
    refill(&bot);
    let person = signed(
        &member,
        &bot,
        &space,
        press(&space, "vote:yes", &[]),
        |_| {},
    );
    peer.write(RoomScopedFrameKind::BotInteraction(person))
        .await;
    assert!(eventually(LIVE_BOUND, || refused(&bot, "not_a_bot") == 1).await);
    assert!(drain(&mut space.script).is_empty());
    peer.stop().await;
}

/// A member who does not read the channel is dropped without an answer, and a second member's
/// session never carries another member's interaction or its reply.
#[tokio::test(start_paused = true)]
async fn non_readers_are_dropped_and_interactions_stay_between_caller_and_bot() {
    let bot = TestAccount::create("bi-reader-bot", "Bot").await;
    let member = TestAccount::create("bi-reader-member", "Member").await;
    let watcher = TestAccount::create("bi-reader-watcher", "Watcher").await;
    let mut space = bot_space(&bot, &[&member, &watcher]).await;
    let rooms = bot.app.scoped_rooms();
    let private = rooms
        .create_channel_with_access(&bot.device, space.room_id, "private", &[], 2_000)
        .expect("create a private channel");
    let hidden = rooms
        .send_bot_message(
            &bot.device,
            space.room_id,
            private,
            None,
            None,
            "Hidden poll",
            poll_rich("Hidden"),
            now_ms(),
        )
        .expect("post in the private channel")
        .operation_id;
    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &bot, space.room_id).await;
    let mut other = ManualPeer::connect(&network, &watcher, &bot, space.room_id).await;

    let unread = signed(
        &member,
        &bot,
        &space,
        BotInteractionTarget::Component {
            message: hidden,
            custom_id: text("vote:yes"),
            values: BoundedVec::default(),
        },
        |body| body.channel_id = private,
    );
    let unread_id = unread.unsigned.call_id;
    peer.write(RoomScopedFrameKind::BotInteraction(unread))
        .await;
    assert!(eventually(LIVE_BOUND, || refused(&bot, "not_a_reader") == 1).await);
    assert_eq!(peer.reply(unread_id, Duration::from_secs(2)).await, None);

    let seen = signed(
        &member,
        &bot,
        &space,
        press(&space, "vote:yes", &[]),
        |_| {},
    );
    let seen_id = seen.unsigned.call_id;
    peer.write(RoomScopedFrameKind::BotInteraction(seen)).await;
    assert!(eventually(LIVE_BOUND, || !drain(&mut space.script).is_empty()).await);
    rooms
        .reply_bot_interaction(
            space.room_id,
            member.account_id(),
            seen_id,
            BotReplyAnswer::Ack,
        )
        .expect("the bot answers");
    assert_eq!(
        peer.reply(seen_id, LIVE_BOUND).await,
        Some(BotReplyBody::Ack)
    );
    let leaked = other
        .next_frame(Duration::from_secs(3), |kind| {
            matches!(
                kind,
                RoomScopedFrameKind::BotInteraction(_)
                    | RoomScopedFrameKind::BotInteractionReply(_)
            )
            .then_some(())
        })
        .await;
    assert_eq!(leaked, None, "the watcher saw another member's interaction");
    peer.stop().await;
    other.stop().await;
}

/// The whole path between two real devices: the member presses the bot's card and gets the
/// bot's ephemeral answer, calls its Yapp and gets the result; nothing of either is stored on
/// either side; the bot's edit of its card reaches the member; a deployer that is no bot
/// refuses a Yapp call; replies are taken only for calls that wait, and a call nobody answers
/// times out.
#[tokio::test(start_paused = true)]
async fn the_member_s_device_presses_calls_and_sees_the_edit_end_to_end() {
    let bot = TestAccount::create("bi-e2e-bot", "Bot").await;
    let member = TestAccount::create("bi-e2e-member", "Member").await;
    let mut space = bot_space(&bot, &[&member]).await;

    let network = MemoryNetwork::new();
    let (member_link, bot_link) =
        dial_between(&network, member.endpoint_id(), bot.endpoint_id()).await;
    let (initiated, accepted): (Result<EstablishedScopedSession, _>, _) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            member_link.clone(),
            space.room_id,
            &member.device,
            2_000
        ),
        scoped_session_accept(&bot.app, bot_link.clone(), &bot.device, 2_000),
    );
    let member_session = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        member_link,
        initiated.expect("the member initiates"),
        Arc::clone(&member.device),
    );
    let bot_session = sync::spawn_scoped_sync(
        Arc::clone(&bot.app),
        bot_link,
        accepted.expect("the bot accepts"),
        Arc::clone(&bot.device),
    );
    let member_rooms = member.app.scoped_rooms();
    let card_shown = || {
        member_rooms
            .shown_message_body(&member.device, space.room_id, space.channel_id, space.card)
            .ok()
            .flatten()
            .is_some()
            && super::member_profiles::member_automated(
                &member.app,
                space.room_id,
                bot.account_id(),
                member.account_id(),
            )
    };
    assert!(
        eventually(Duration::from_secs(60), card_shown).await,
        "the member never held the bot's card and flag"
    );
    // A Yapp the member, no bot, posts: calls to it refuse.
    let (person_app, _, _) = post_app(&member, space.room_id, space.channel_id, now_ms()).await;
    let messages_before = member_rooms
        .messages(
            &member.device,
            space.room_id,
            space.channel_id,
            super::ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .map(|page| page.messages.len())
        .unwrap_or_default();

    // Press, answered ephemerally.
    let waiter = member_rooms
        .press_bot_component(
            &member.device,
            space.room_id,
            space.channel_id,
            space.card,
            "vote:yes",
            &[],
        )
        .expect("press the button");
    let script = &mut space.script;
    let mut seen = Vec::new();
    assert!(
        eventually(LIVE_BOUND, || {
            seen.extend(drain(script));
            !seen.is_empty()
        })
        .await
    );
    bot.app
        .scoped_rooms()
        .reply_bot_interaction(
            space.room_id,
            seen[0].sender,
            seen[0].call_id,
            BotReplyAnswer::Ephemeral {
                text: Some("Thanks".to_owned()),
                embeds: BoundedVec::default(),
            },
        )
        .unwrap();
    match waiter.outcome().await {
        BotInteractionOutcome::Ephemeral(message) => {
            assert_eq!(message.text.unwrap().as_str(), "Thanks");
        }
        other => panic!("unexpected outcome {other:?}"),
    }

    // A Yapp call, answered with a result.
    let waiter = member_rooms
        .yapp_host_call(
            &member.device,
            space.room_id,
            space.channel_id,
            space.app_message,
            "score.get",
            &null(),
        )
        .expect("call the Yapp's host");
    let mut seen = Vec::new();
    assert!(
        eventually(LIVE_BOUND, || {
            seen.extend(drain(&mut space.script));
            !seen.is_empty()
        })
        .await
    );
    bot.app
        .scoped_rooms()
        .reply_bot_interaction(
            space.room_id,
            seen[0].sender,
            seen[0].call_id,
            BotReplyAnswer::YappResult(HostValue::String("7".to_owned())),
        )
        .unwrap();
    match waiter.outcome().await {
        BotInteractionOutcome::YappResult(bytes) => assert_eq!(
            HostValue::decode(&bytes, 64 * 1024).unwrap(),
            HostValue::String("7".to_owned())
        ),
        other => panic!("unexpected outcome {other:?}"),
    }
    // Nothing of either was stored.
    let messages_after = member_rooms
        .messages(
            &member.device,
            space.room_id,
            space.channel_id,
            super::ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .map(|page| page.messages.len())
        .unwrap_or_default();
    assert_eq!(
        messages_before, messages_after,
        "an ephemeral reply was stored"
    );

    // A deployer that is no bot.
    let person_app_held = || {
        bot.app
            .scoped_rooms()
            .resolve_message(space.room_id, space.channel_id, person_app)
            .ok()
            .flatten()
            .is_some()
    };
    assert!(eventually(Duration::from_secs(60), person_app_held).await);
    assert!(matches!(
        bot.app.scoped_rooms().yapp_host_call(
            &bot.device,
            space.room_id,
            space.channel_id,
            person_app,
            "score.get",
            &null(),
        ),
        Err(ScopedRoomError::YappHostNotABot)
    ));
    // ADR 0069 `deployerIsBot`: set for the bot's Yapp on the member's device, never for the
    // person's Yapp, on either device.
    let deployer_is_bot = |account: &TestAccount, message| {
        let record = account
            .app
            .scoped_rooms()
            .channel_app_instance(&account.device, space.room_id, space.channel_id, message)
            .expect("read the instance")
            .expect("the message starts a Yapp");
        account.app.webxdc().deployer_automated(&record)
    };
    assert!(deployer_is_bot(&member, space.app_message));
    assert!(!deployer_is_bot(&member, person_app));
    assert!(!deployer_is_bot(&bot, person_app));
    // Params refused before anything is sent.
    assert!(matches!(
        member_rooms.yapp_host_call(
            &member.device,
            space.room_id,
            space.channel_id,
            space.app_message,
            "score.get",
            &[9],
        ),
        Err(ScopedRoomError::BotCall(BotReplyError::INVALID_PARAMS))
    ));

    // An unanswered call times out, and a late or foreign reply is never taken.
    let waiter = member_rooms
        .press_bot_component(
            &member.device,
            space.room_id,
            space.channel_id,
            space.card,
            "vote:no",
            &[],
        )
        .unwrap();
    let call_id = waiter.call_id();
    super::bot_interactions::reply_received(
        &member.app,
        space.room_id,
        member.account_id(),
        hub_core::bot_interaction::BotInteractionReply {
            version: WireVersion::new(),
            call_id,
            body: BotReplyBody::Ack,
            ext: OpaqueExtensions::default(),
        },
    );
    assert_eq!(
        waiter.outcome().await,
        BotInteractionOutcome::Failed(BotReplyError::TIMEOUT)
    );
    assert_eq!(
        member
            .app
            .scoped_room_runtime
            .bot_interactions()
            .outstanding_count(),
        0
    );

    // The caller's own pace: a hundred calls in a burst send at most the bucket's ten and what
    // refills in the time they take; the rest are refused here, with no frame.
    let mut sent = 0;
    for _ in 0..100 {
        match member_rooms.yapp_host_call(
            &member.device,
            space.room_id,
            space.channel_id,
            space.app_message,
            "score.get",
            &null(),
        ) {
            Ok(_) => sent += 1,
            Err(ScopedRoomError::BotCall(BotReplyError::RATE_LIMITED)) => {}
            Err(other) => panic!("unexpected {other:?}"),
        }
    }
    assert!((5..=15).contains(&sent), "{sent} calls went out");
    tokio::time::sleep(Duration::from_secs(6)).await;

    // At most sixteen calls wait per message, whatever the pace allows.
    let loose = super::bot_interactions::BotRate {
        per_second: 1_000.0,
        burst: 1_000.0,
    };
    member
        .app
        .scoped_room_runtime
        .bot_interactions()
        .set_caller_rates(loose, loose);
    let mut waiters = Vec::new();
    for _ in 0..16 {
        waiters.push(
            member_rooms
                .press_bot_component(
                    &member.device,
                    space.room_id,
                    space.channel_id,
                    space.card,
                    "vote:no",
                    &[],
                )
                .unwrap(),
        );
    }
    assert!(matches!(
        member_rooms.press_bot_component(
            &member.device,
            space.room_id,
            space.channel_id,
            space.card,
            "vote:no",
            &[],
        ),
        Err(ScopedRoomError::BotCall(BotReplyError::RATE_LIMITED))
    ));
    drop(waiters);

    // The bot edits its card: the member sees the new embed and components.
    bot.app
        .scoped_rooms()
        .edit_bot_message(
            &bot.device,
            space.room_id,
            space.channel_id,
            space.card,
            "Poll closed",
            poll_rich("Closed"),
            now_ms(),
        )
        .expect("the bot edits its card");
    let edited = || {
        member_rooms
            .shown_message_body(&member.device, space.room_id, space.channel_id, space.card)
            .ok()
            .flatten()
            .and_then(|body| body.payload.ext.embeds)
            .is_some_and(|embeds| {
                embeds.as_slice()[0]
                    .title
                    .as_ref()
                    .is_some_and(|title| title.as_str() == "Closed")
            })
    };
    assert!(
        eventually(Duration::from_secs(60), edited).await,
        "the member never saw the edit"
    );

    let _ = member_session.stop().await;
    let _ = bot_session.stop().await;
}

/// Two callers may pick the same call id: each holds its own call and hears its own answer.
#[tokio::test(start_paused = true)]
async fn two_callers_with_one_call_id_each_get_their_own_reply() {
    let bot = TestAccount::create("bi-same-id-bot", "Bot").await;
    let member = TestAccount::create("bi-same-id-member", "Member").await;
    let other = TestAccount::create("bi-same-id-other", "Other").await;
    let mut space = bot_space(&bot, &[&member, &other]).await;
    let network = MemoryNetwork::new();
    let mut first = ManualPeer::connect(&network, &member, &bot, space.room_id).await;
    let mut second = ManualPeer::connect(&network, &other, &bot, space.room_id).await;
    let call_id = [0x42; 16];
    let mine = signed(
        &member,
        &bot,
        &space,
        press(&space, "vote:yes", &[]),
        |body| {
            body.call_id = call_id;
        },
    );
    let theirs = signed(
        &other,
        &bot,
        &space,
        press(&space, "vote:no", &[]),
        |body| {
            body.call_id = call_id;
        },
    );
    first.write(RoomScopedFrameKind::BotInteraction(mine)).await;
    second
        .write(RoomScopedFrameKind::BotInteraction(theirs))
        .await;
    let mut seen = Vec::new();
    assert!(
        eventually(LIVE_BOUND, || {
            seen.extend(drain(&mut space.script));
            seen.len() == 2
        })
        .await,
        "both calls reached the script"
    );
    let rooms = bot.app.scoped_rooms();
    for (sender, text) in [
        (member.account_id(), "for member"),
        (other.account_id(), "for other"),
    ] {
        rooms
            .reply_bot_interaction(
                space.room_id,
                sender,
                call_id,
                BotReplyAnswer::Ephemeral {
                    text: Some(text.to_owned()),
                    embeds: BoundedVec::default(),
                },
            )
            .expect("each caller's call waits");
    }
    for (peer, text) in [(&mut first, "for member"), (&mut second, "for other")] {
        match peer.reply(call_id, LIVE_BOUND).await {
            Some(BotReplyBody::Ephemeral(message)) => {
                assert_eq!(message.text.unwrap().as_str(), text);
            }
            other => panic!("unexpected reply {other:?}"),
        }
    }
    first.stop().await;
    second.stop().await;
}

/// Calls waiting for a session with one bot ask for one introduction, not one each.
#[tokio::test(start_paused = true)]
async fn held_calls_for_one_bot_ask_for_one_introduction() {
    let account = TestAccount::create("bi-intro", "Member").await;
    let bots = account.app.scoped_room_runtime.bot_interactions();
    let room = RoomId::from_bytes([1; 32]);
    let bot = AccountId::from_bytes([2; 32]);
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::PresenceRequest {
            topic: space_topic(room),
            with_last_seen: false,
            after: None,
        },
    };
    assert!(bots.hold_send_for_test(room, bot, frame.clone()));
    assert!(!bots.hold_send_for_test(room, bot, frame.clone()));
    assert!(bots.hold_send_for_test(room, AccountId::from_bytes([3; 32]), frame));
}

/// A bot stays a bot right after its own profile moves on (the AI badge, its command list):
/// the kept local profile names the previous revision until the publication runtime's next
/// pass, and the check must not read that as "not automated" (rank 77: `scoped_not_a_bot`
/// right after `bot mcp enable`).
#[tokio::test(start_paused = true)]
async fn a_bot_sends_components_right_after_its_profile_moves() {
    let owner = TestAccount::create("bi-badge-owner", "Owner").await;
    let room_id = space_with_members(&owner, &[], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .unwrap();
    owner.become_bot();
    let send = |text: &str| {
        owner.app.scoped_rooms().send_bot_message(
            &owner.device,
            room_id,
            channel_id,
            None,
            None,
            text,
            poll_rich(text),
            now_ms(),
        )
    };
    assert!(send("before").is_ok(), "the kept profile is read here");
    // A new profile revision, with no announce pass yet.
    owner
        .app
        .profile_authoring()
        .set_ai_operated(&owner.device, true, 2_000)
        .expect("show the AI badge");
    // Any reader of the account view (a sync, the UI) publishes the new revision's view.
    owner
        .app
        .current_view(owner.account_id())
        .expect("the account view after the write");
    assert!(
        send("after").is_ok(),
        "a bot whose profile just moved is still a bot"
    );
}

/// Only an automated account sends or edits embeds and components.
#[tokio::test(start_paused = true)]
async fn only_a_bot_sends_embeds_and_components() {
    let owner = TestAccount::create("bi-person-owner", "Owner").await;
    let room_id = space_with_members(&owner, &[], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_500)
        .unwrap();
    assert!(matches!(
        owner.app.scoped_rooms().send_bot_message(
            &owner.device,
            room_id,
            channel_id,
            None,
            None,
            "Poll",
            poll_rich("Poll"),
            now_ms(),
        ),
        Err(ScopedRoomError::NotABot)
    ));
    owner.become_bot();
    let mut bad = poll_rich("Poll");
    if let Some(embeds) = &mut bad.embeds {
        let mut list = embeds.as_slice().to_vec();
        list[0].url = Some(text("javascript:alert(1)"));
        *embeds = BoundedVec::new(list).unwrap();
    }
    assert!(matches!(
        owner.app.scoped_rooms().send_bot_message(
            &owner.device,
            room_id,
            channel_id,
            None,
            None,
            "Poll",
            bad,
            now_ms(),
        ),
        Err(ScopedRoomError::InvalidBotMessage)
    ));
}
