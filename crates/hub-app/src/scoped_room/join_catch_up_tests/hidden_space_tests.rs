//! Owner decision (2026-10-25): a Space the account's directory hides here -- a leave or
//! removal another device of the account recorded, while this device's own state still shows
//! the membership -- answers anyone dialing for it exactly as a Space this device never held,
//! through the session runtime's own accept path.

use super::*;
use crate::scoped_room::space_directory;

/// Hides `room` on `account` as a leave another device of the account recorded does: a LEFT
/// of the incarnation this device's own state still shows live.
fn hide(account: &TestAccount, room: RoomId) {
    let local = account.account_id();
    let state = governance::state(&account.app, room).unwrap();
    let incarnation = state.membership(local).expect("a member here");
    account
        .app
        .scoped_rooms()
        .record_space_left(&account.device, room, incarnation, test_now_ms())
        .unwrap();
    let directory = account.app.scoped_rooms().space_directory().unwrap();
    let state = governance::state(&account.app, room).unwrap();
    assert!(state.is_member(local), "its own state still shows it");
    assert!(space_directory::space_hidden(&directory, &state, local));
}

/// What a dialer sends once its handshake is through.
#[derive(Clone, Debug)]
enum Opening {
    /// A join-link request.
    JoinLink,
    /// A member's opening that names no Space heads.
    NoHeads,
    /// A member's opening naming a head nobody has, which it then never delivers.
    FakeHead,
    /// A member's opening naming this operation's id, which it pushes when asked for it.
    Push(Box<SignedRoomScopedOperation>),
}

/// What dialing `target` for `room` shows `prober` past the handshake: every frame `target`
/// writes, byte for byte, the link's close code and reason, how the catch-up ended with its
/// BUSY delay, and whether the pair cools down.
#[derive(Debug, PartialEq)]
struct Seen {
    frames: Vec<Vec<u8>>,
    close: (u32, Vec<u8>),
    ended: Vec<(Recovered, u32)>,
    cooling_down: bool,
}

impl Seen {
    fn kinds(&self) -> Vec<RoomScopedFrameKind> {
        self.frames
            .iter()
            .map(|body| decode_canonical_body::<RoomScopedFrame>(body).unwrap().kind)
            .collect()
    }
}

async fn probe(
    prober: &TestAccount,
    target: &TestAccount,
    network: &MemoryNetwork,
    room: RoomId,
    opening: &Opening,
) -> Seen {
    let earlier = ended_with(target, prober.account_id()).len();
    let (link, mut send, mut recv) = stranger_stream(prober, target, network, room).await;
    let mut pushing = None;
    match opening {
        Opening::JoinLink => {
            let request = RoomScopedFrameKind::JoinLinkRequest {
                display_name: None,
                ext: Default::default(),
            };
            write(&mut send, request).await.unwrap();
        }
        Opening::NoHeads => {
            write(&mut send, voice(room)).await.unwrap();
            write(&mut send, heads(room, vec![])).await.unwrap();
        }
        Opening::FakeHead => {
            let fake = RoomOperationId::from_bytes([0x73; 32]);
            write(&mut send, voice(room)).await.unwrap();
            write(&mut send, heads(room, vec![fake])).await.unwrap();
        }
        Opening::Push(op) => {
            let head = op.unsigned.operation_id;
            write(&mut send, voice(room)).await.unwrap();
            write(&mut send, heads(room, vec![head])).await.unwrap();
            pushing = Some(op.clone());
        }
    }
    let mut frames = Vec::new();
    loop {
        // A catch-up ends within a few frames; a sync session would never close.
        assert!(frames.len() < 32, "no close: {} frames", frames.len());
        let raw = hub_net::read_frame_generic(
            &mut recv,
            &[MessageType::RoomScoped],
            Duration::from_secs(60),
        )
        .await
        .unwrap();
        let kind = decode_canonical_body::<RoomScopedFrame>(raw.body())
            .unwrap()
            .kind;
        frames.push(raw.body().to_vec());
        match kind {
            RoomScopedFrameKind::Close { .. } => break,
            RoomScopedFrameKind::WantOps { operation_ids } => {
                if let Some(op) = pushing
                    .take_if(|op| operation_ids.as_slice().contains(&op.unsigned.operation_id))
                {
                    write(&mut send, push(vec![*op])).await.unwrap();
                }
            }
            _ => {}
        }
    }
    send.shutdown().await.unwrap();
    let closed = link.closed().await;
    settle().await;
    Seen {
        frames,
        close: (closed.code, closed.reason),
        ended: ended_with(target, prober.account_id())[earlier..].to_vec(),
        cooling_down: cooling_down(target, room, prober.account_id()),
    }
}

/// A stranger, one of the Space's own members, a banned account and an invited one, dialing a
/// member device for the Space it hides, see exactly what they see dialing it for a room id it
/// never held -- frame for frame, the same link close, the same BUSY and the same cooldown --
/// whatever they open with, a repeat in the cooldown included. The Space's store is left as it
/// was.
#[tokio::test(start_paused = true)]
async fn a_hidden_space_answers_strangers_and_members_as_an_unknown_room() {
    let owner = TestAccount::create("hidden-owner").await;
    let member = TestAccount::create("hidden-member").await;
    let stranger = TestAccount::create("hidden-stranger").await;
    let banned = TestAccount::create("hidden-banned").await;
    let invited = TestAccount::create("hidden-invited").await;
    let network = MemoryNetwork::new();
    let (room, _) = joined_then_offline(&owner, &member, &network).await;
    let rooms = owner.app.scoped_rooms();
    rooms
        .ban_member(
            &owner.device,
            room,
            banned.account_id(),
            None,
            test_now_ms(),
        )
        .unwrap();
    rooms
        .invite(&owner.device, room, invited.account_id(), test_now_ms())
        .unwrap();
    let ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room)).unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room, ops, Vec::new())
        .unwrap();
    let state = governance::state(&member.app, room).unwrap();
    assert!(state.is_banned(banned.account_id()));
    let now = test_now_ms();
    assert!(
        state
            .open_invites_to(invited.account_id(), now)
            .next()
            .is_some()
    );
    hide(&member, room);
    let before = space_ops(&member, room);
    let unknown = RoomId::from_bytes([0x5f; 32]);
    let runtime = spawn_runtime(&member, &network);
    let openings = [
        Opening::JoinLink,
        Opening::NoHeads,
        Opening::FakeHead,
        Opening::FakeHead,
    ];
    let probers = [
        (&stranger, "stranger"),
        (&owner, "member"),
        (&banned, "banned"),
        (&invited, "invited"),
    ];
    for (prober, who) in probers {
        for opening in &openings {
            let hidden = probe(prober, &member, &network, room, opening).await;
            let never_held = probe(prober, &member, &network, unknown, opening).await;
            assert_eq!(hidden, never_held, "{who}, {opening:?}");
            let expected = match opening {
                Opening::JoinLink => RoomScopedCloseCode::UNAUTHORIZED,
                _ => RoomScopedCloseCode::BUSY,
            };
            assert!(
                matches!(
                    hidden.kinds().last(),
                    Some(RoomScopedFrameKind::Close { code, .. }) if *code == expected
                ),
                "{who}, {opening:?}: {:?}",
                hidden.kinds()
            );
        }
    }
    assert_eq!(space_ops(&member, room), before);
    runtime.shutdown().await.unwrap();
}

/// The session runtime's own directory read fails, so it holds none, and the Space's own
/// member dials in at once: the accept path reads the directory itself, and the hidden Space
/// still answers exactly as a room id this device never held.
#[tokio::test(start_paused = true)]
async fn a_hidden_space_answers_as_unknown_before_the_runtime_holds_a_directory() {
    let owner = TestAccount::create("hidden-unread-owner").await;
    let member = TestAccount::create("hidden-unread-member").await;
    let network = MemoryNetwork::new();
    let (room, _) = joined_then_offline(&owner, &member, &network).await;
    hide(&member, room);
    member
        .app
        .scoped_room_runtime
        .runtime_directory_unread
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let runtime = spawn_runtime(&member, &network);
    let unknown = RoomId::from_bytes([0x5e; 32]);
    for opening in [Opening::JoinLink, Opening::NoHeads, Opening::FakeHead] {
        let hidden = probe(&owner, &member, &network, room, &opening).await;
        let never_held = probe(&owner, &member, &network, unknown, &opening).await;
        assert_eq!(hidden, never_held, "{opening:?}");
    }
    runtime.shutdown().await.unwrap();
}

/// A member of a Space hidden here, pushing the Space's genuine genesis, gets exactly what a
/// device that never held the Space gives it: WantOps for what it named, no heads of this
/// device's frontier, no authority asked for, nothing admitted, BUSY 5000 and a cooldown.
#[tokio::test(start_paused = true)]
async fn a_hidden_space_answers_its_own_governance_as_a_device_that_never_held_it() {
    let owner = TestAccount::create("hidden-gov-owner").await;
    let member = TestAccount::create("hidden-gov-member").await;
    let fresh = TestAccount::create("hidden-gov-fresh").await;
    let network = MemoryNetwork::new();
    let (room, _) = joined_then_offline(&owner, &member, &network).await;
    hide(&member, room);
    let before = space_ops(&member, room);
    // The owner's first operation: an author both devices resolve, from the handshake.
    let genesis =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
            .unwrap()
            .into_iter()
            .filter(|op| op.unsigned.id_body.author_account_id == owner.account_id())
            .min_by_key(|op| op.unsigned.id_body.author_seq)
            .unwrap();
    assert!(matches!(
        decode_room_scoped_control_action(&genesis),
        Ok(DecodedRoomScopedControlAction::SpaceCreated(_))
    ));
    assert!(before.contains(&genesis.unsigned.operation_id));
    let member_runtime = spawn_runtime(&member, &network);
    let fresh_runtime = spawn_runtime(&fresh, &network);
    let opening = Opening::Push(Box::new(genesis));
    let hidden = probe(&owner, &member, &network, room, &opening).await;
    let never_held = probe(&owner, &fresh, &network, room, &opening).await;
    assert_eq!(hidden, never_held);
    let kinds = hidden.kinds();
    assert!(
        matches!(kinds[0], RoomScopedFrameKind::WantOps { .. }),
        "{kinds:?}"
    );
    assert!(
        !kinds.iter().any(|kind| matches!(
            kind,
            RoomScopedFrameKind::Heads { .. } | RoomScopedFrameKind::AuthorityRequest { .. }
        )),
        "{kinds:?}"
    );
    assert_eq!(
        hidden.ended,
        vec![(Recovered::Refused("holds_nothing"), 5_000)]
    );
    assert!(hidden.cooling_down);
    assert_eq!(space_ops(&member, room), before);
    assert!(space_ops(&fresh, room).is_empty(), "no peer plants a Space");
    fresh_runtime.shutdown().await.unwrap();
    member_runtime.shutdown().await.unwrap();
}

/// Nothing dials anyone for a Space hidden here, whatever asks: a fetch's targeted dial
/// reaches nobody -- a dial would show the Space's member that this device holds it, even if
/// the session it brought then ended at once.
#[tokio::test(start_paused = true)]
async fn a_hidden_space_is_dialed_for_nothing() {
    let owner = TestAccount::create("hidden-dial-owner").await;
    let member = TestAccount::create("hidden-dial-member").await;
    let network = MemoryNetwork::new();
    let (room, _) = joined_then_offline(&owner, &member, &network).await;
    hide(&member, room);
    // The owner's endpoint takes every dial itself.
    let listener = network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN);
    let member_runtime = spawn_runtime(&member, &network);
    assert!(
        !member_runtime
            .ensure_session_with(room, owner.account_id())
            .await
    );
    let dialed = tokio::time::timeout(Duration::from_secs(10), listener.accept()).await;
    assert!(dialed.is_err(), "a dial reached the Space's member");
    member_runtime.shutdown().await.unwrap();
}

/// A device in voice in a Space when a leave another device of the account recorded hides it
/// leaves the voice channel, so its voice links answer for the Space as for one it never held.
#[tokio::test(start_paused = true)]
async fn a_hidden_space_takes_this_device_out_of_its_voice_channel() {
    use hub_core::room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode};
    let owner = TestAccount::create("hidden-voice-owner").await;
    let network = MemoryNetwork::new();
    let (room, _, _) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::OPEN,
        test_now_ms(),
    );
    let rooms = owner.app.scoped_rooms();
    let voice = rooms
        .create_voice_channel(
            &owner.device,
            room,
            "voice",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            test_now_ms(),
        )
        .unwrap();
    rooms.join_voice(&owner.device, room, voice).unwrap();
    assert_eq!(rooms.local_voice_channel(), Some((room, voice)));
    hide(&owner, room);
    let runtime = spawn_runtime(&owner, &network);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(rooms.local_voice_channel(), None);
    runtime.shutdown().await.unwrap();
}
