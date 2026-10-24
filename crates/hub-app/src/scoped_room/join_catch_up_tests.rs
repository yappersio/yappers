use super::super::join_link_tests::{
    TestAccount, has_message_text, owner_creates_space_with_history_and_join_link, settle,
    spawn_runtime, test_now_ms, wait_for,
};
use super::super::{ScopedJoinLinkRedemption, ScopedRoomSessionRuntime};
use super::*;
use crate::ScopedJoinLink;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::RoomOperationId,
    message::MessageType,
    room_scoped_session::{
        RoomScopedCloseCode, RoomScopedFrame, RoomScopedFrameKind, RoomScopedHeadsList,
        RoomScopedObjectBatch, RoomScopedOpsList,
    },
    wire::WireVersion,
};
use hub_core::{
    room_scoped_control::RoomScopedJoinPolicy, room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_net::{MemoryNetwork, ScopedDialer, ScopedListener};
use std::collections::BTreeSet;
use tokio::io::AsyncWriteExt;

async fn write(
    send: &mut hub_net::ScopedSendStream,
    kind: RoomScopedFrameKind,
) -> Result<usize, hub_net::GenericFrameIoError> {
    let body = encode_canonical_body(&RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    })
    .unwrap();
    hub_net::write_frame_generic(
        send,
        MessageType::RoomScoped,
        &body,
        Duration::from_secs(10),
    )
    .await?;
    Ok(hub_core::frame::FRAME_HEADER_LEN + body.len())
}
fn heads(room: RoomId, ids: Vec<RoomOperationId>) -> RoomScopedFrameKind {
    let scope = authoring::space_scope(room);
    RoomScopedFrameKind::Heads {
        scope,
        generation: authoring::genesis_scope_proof(scope).unwrap().generation,
        heads: RoomScopedHeadsList::new(ids).unwrap(),
        page: 0,
    }
}
async fn read(recv: &mut hub_net::ScopedRecvStream) -> RoomScopedFrameKind {
    let raw =
        hub_net::read_frame_generic(recv, &[MessageType::RoomScoped], Duration::from_secs(15))
            .await
            .unwrap();
    decode_canonical_body::<RoomScopedFrame>(raw.body())
        .unwrap()
        .kind
}

fn push(ops: Vec<SignedRoomScopedOperation>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::OpsPush {
        ops: RoomScopedOpsList::new(ops).unwrap(),
        objects: RoomScopedObjectBatch::new(vec![]).unwrap(),
        ext: Default::default(),
    }
}
/// The next frame past this device's Space-governance heads, the only heads a catch-up sends.
async fn read_past_heads(
    room: RoomId,
    recv: &mut hub_net::ScopedRecvStream,
) -> RoomScopedFrameKind {
    loop {
        match read(recv).await {
            RoomScopedFrameKind::Heads { scope, .. } => {
                assert_eq!(scope, authoring::space_scope(room));
            }
            other => return other,
        }
    }
}

/// Ids of `account`'s Space-governance operations of `room`.
fn space_ops(account: &TestAccount, room: RoomId) -> BTreeSet<RoomOperationId> {
    authoring::fetch_scope_operations(account.app.store(), authoring::space_scope(room))
        .unwrap()
        .into_iter()
        .map(|op| op.unsigned.operation_id)
        .collect()
}

/// `count` owner invites of fresh accounts: Space governance this Space's other devices lack.
fn author_invites(owner: &TestAccount, room: RoomId, count: usize, seed: u8) {
    let now = test_now_ms();
    for n in 0..count {
        let mut id = [seed; 32];
        id[..8].copy_from_slice(&(n as u64).to_le_bytes());
        owner
            .app
            .scoped_rooms()
            .invite(
                &owner.device,
                room,
                AccountId::from_bytes(id),
                now + n as u64,
            )
            .unwrap();
    }
}

/// A Requester session to `target`'s runtime: the handshake done and the sync stream open.
async fn stranger_stream(
    stranger: &TestAccount,
    target: &TestAccount,
    network: &MemoryNetwork,
    room: RoomId,
) -> (
    Arc<dyn hub_net::ScopedLink>,
    hub_net::ScopedSendStream,
    hub_net::ScopedRecvStream,
) {
    let link = network
        .dialer(stranger.endpoint_id())
        .dial(
            hub_net::endpoint_addr_from_id(target.endpoint_id()).unwrap(),
            ROOM_SCOPED_SESSION_ALPN,
        )
        .await
        .unwrap();
    let session = crate::scoped_room::scoped_session_initiate(
        &stranger.app,
        link.clone(),
        room,
        &stranger.device,
        test_now_ms(),
    )
    .await
    .unwrap();
    let (send, recv) = crate::scoped_room::sync::establish_sync_stream(&link, &session)
        .await
        .unwrap();
    (link, send, recv)
}

fn voice(room: RoomId) -> RoomScopedFrameKind {
    let topic = hub_core::room_scoped_session::derive_room_scoped_gossip_topic(
        &authoring::space_scope(room),
    )
    .unwrap()
    .unwrap();
    RoomScopedFrameKind::VoiceStateRequest { topic }
}

/// Past the strangers' first-heads deadline and their sessions' close.
const UNKNOWN_ACCEPT_RELEASE: Duration = Duration::from_secs(6);

/// What [`returning_member_scenario`] adds to the plain case.
#[derive(Default)]
struct Scenario {
    /// Owner invites authored before X joins.
    history: usize,
    /// Strangers holding sessions to X that show no heads.
    idle: usize,
    /// Strangers naming fake heads: they take X's catch-up slots and lose them, with a
    /// cooldown, for delivering nothing, before N dials.
    fake: usize,
    /// A transient fault fails X's first admission.
    transient: bool,
    /// X authors a governance operation while offline, which N never receives.
    offline_op: bool,
}

/// The returning member X learns the newcomer N from N alone.
async fn returning_member_scenario(tag: &str, case: Scenario) {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init(); // DEBUGTMP
    let Scenario {
        history,
        idle,
        fake,
        transient,
        offline_op,
    } = case;
    let owner = TestAccount::create(&format!("{tag}-owner")).await;
    let first = TestAccount::create(&format!("{tag}-returning")).await;
    let second = TestAccount::create(&format!("{tag}-newcomer")).await;
    // N is the larger account: the short BUSY must also bypass the ordinary
    // losing-dialer's five-second yield, not only the 60-second protocol floor.
    let (returning, newcomer) = if first.account_id() < second.account_id() {
        (first, second)
    } else {
        (second, first)
    };
    let network = MemoryNetwork::new();
    let (room, channel, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::OPEN,
        test_now_ms(),
    );
    author_invites(&owner, room, history, 0xa5);
    assert!(space_ops(&owner, room).len() > history);
    let text = link.into_text().unwrap();
    let issuer = spawn_runtime(&owner, &network);
    let old = spawn_runtime(&returning, &network);
    assert_eq!(
        old.redeem_join_link(ScopedJoinLink::parse(&text).unwrap(), None, None)
            .await
            .unwrap(),
        ScopedJoinLinkRedemption::Joined(room)
    );
    wait_for(|| has_message_text(&returning, room, channel, "before you joined")).await;
    if offline_op {
        // X may invite, so it can author Space governance alone.
        use hub_core::room_permissions::RoomPermissions;
        let rooms = owner.app.scoped_rooms();
        let role = rooms
            .define_role(
                &owner.device,
                room,
                "Greeters",
                RoomPermissions::INVITE,
                Default::default(),
                test_now_ms(),
            )
            .unwrap();
        rooms
            .assign_role(
                &owner.device,
                room,
                role,
                returning.account_id(),
                test_now_ms(),
            )
            .unwrap();
        wait_for(|| {
            governance::state(&returning.app, room)
                .unwrap()
                .permission_of(returning.account_id())
                .is_some_and(|mask| mask.contains(RoomPermissions::INVITE))
        })
        .await;
    }
    old.shutdown().await.unwrap(); // X is offline before N is admitted.
    if offline_op {
        author_invites(&returning, room, 1, 0x5a); // A head of X's that N lacks.
    }
    let new_runtime = spawn_runtime(&newcomer, &network);
    assert_eq!(
        new_runtime
            .redeem_join_link(ScopedJoinLink::parse(&text).unwrap(), None, None)
            .await
            .unwrap(),
        ScopedJoinLinkRedemption::Joined(room)
    );
    wait_for(|| {
        has_message_text(&newcomer, room, channel, "before you joined")
            && newcomer
                .app
                .scoped_rooms()
                .resolve_authority(room, returning.account_id())
                .is_ok()
    })
    .await;
    new_runtime.shutdown().await.unwrap();
    issuer.shutdown().await.unwrap(); // No third member can deliver N's admission to X.
    assert!(
        !governance::state(&returning.app, room)
            .unwrap()
            .is_member(newcomer.account_id())
    );
    let returned = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&returning.app),
        returning.identity,
        Arc::clone(&returning.device),
        network.dialer(returning.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(returning.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
            as Arc<dyn ScopedListener>,
        crate::scoped_room::session_runtime::ScopedSessionFanout {
            outbound_target_per_room: 0,
            inbound_limit_per_room: 15,
        },
    );
    // Idle strangers that never show heads must not hold X's catch-up slots.
    let mut strangers = Vec::new(); // Kept open while their catch-ups run.
    for n in 0..idle {
        let stranger = TestAccount::create(&format!("{tag}-idle-{n}")).await;
        let (link, mut send, recv) = stranger_stream(&stranger, &returning, &network, room).await;
        write(&mut send, voice(room)).await.unwrap();
        strangers.push((stranger, link, send, recv));
    }
    settle().await;
    if idle > 0 {
        // Each stranger is inside the catch-up, yet none holds a slot: a fifth still begins.
        assert!(
            returning
                .app
                .scoped_room_runtime
                .catch_up_first
                .lock()
                .unwrap()
                .is_some()
        );
        let book = &returning.app.scoped_room_runtime.join_catch_ups;
        assert!(!book.0.lock().unwrap().rooms.contains_key(&room));
        let mut probe = book.begin(room, AccountId::from_bytes([0xee; 32])).unwrap();
        (probe.cool_down, probe.completed) = (false, true);
        drop(probe);
        // The network's own unknown-accept pool is a separate bound: free it for N.
        drop(strangers);
        tokio::time::sleep(UNKNOWN_ACCEPT_RELEASE).await;
    }
    // Fake heads take a slot each, which they lose by delivering no verified operation.
    let mut fakes = Vec::new();
    for n in 0..fake {
        let stranger = TestAccount::create(&format!("{tag}-fake-{n}")).await;
        let (link, mut send, mut recv) =
            stranger_stream(&stranger, &returning, &network, room).await;
        write(&mut send, voice(room)).await.unwrap();
        let fake_head = RoomOperationId::from_bytes([0x70 + n as u8; 32]);
        write(&mut send, heads(room, vec![fake_head]))
            .await
            .unwrap();
        assert!(matches!(
            read_past_heads(room, &mut recv).await,
            RoomScopedFrameKind::WantOps { .. }
        ));
        let account = stranger.account_id();
        fakes.push((
            account,
            tokio::spawn(async move {
                let _keep = (stranger, link);
                let end = read_past_heads(room, &mut recv).await;
                let _ = send.shutdown().await;
                end
            }),
        ));
    }
    if fake > 0 {
        let book = &returning.app.scoped_room_runtime.join_catch_ups;
        assert_eq!(book.0.lock().unwrap().rooms[&room].active.len(), fake);
        let start = tokio::time::Instant::now();
        for (account, end) in fakes {
            assert!(matches!(
                end.await.unwrap(),
                RoomScopedFrameKind::Close {
                    code: RoomScopedCloseCode::BUSY,
                    retry_after_ms: Some(5_000)
                }
            ));
            let book = book.0.lock().unwrap();
            assert!(
                book.rooms[&room].failed.contains_key(&account),
                "a fake keeps its cooldown"
            );
            assert!(book.rooms[&room].active.is_empty());
        }
        assert!(start.elapsed() <= FIRST_OPS_DEADLINE + Duration::from_millis(100));
        settle().await;
    }
    returning
        .app
        .scoped_room_runtime
        .catch_up_transient
        .store(transient, std::sync::atomic::Ordering::SeqCst);
    returning
        .app
        .scoped_room_runtime
        .catch_up_sent
        .lock()
        .unwrap()
        .clear();
    let held_before = space_ops(&returning, room);
    *returning
        .app
        .scoped_room_runtime
        .catch_up_first
        .lock()
        .unwrap() = None;
    *newcomer
        .app
        .scoped_room_runtime
        .first_control
        .lock()
        .unwrap() = Some(RoomScopedFrame {
        version: WireVersion::new(),
        kind: voice(room),
    });
    let start = tokio::time::Instant::now();
    let new_runtime = spawn_runtime(&newcomer, &network);
    loop {
        if returned
            .connected_peers(room)
            .await
            .contains(&newcomer.account_id())
        {
            break;
        }
        // A transient fault costs one more BUSY 500 round.
        let bound = if transient { 3 } else { 2 };
        assert!(
            start.elapsed() < Duration::from_secs(bound),
            "a member must redial after BUSY 500, without a protocol/yield floor"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let elapsed = start.elapsed();
    let gained = space_ops(&returning, room).difference(&held_before).count();
    let sent = returning
        .app
        .scoped_room_runtime
        .catch_up_sent
        .lock()
        .unwrap()
        .clone();
    let space = authoring::space_scope(room);
    let (mut heads, mut wants, mut wanted) = (0, 0, 0);
    for kind in &sent {
        match kind {
            RoomScopedFrameKind::Heads { scope, .. } if *scope == space => heads += 1,
            RoomScopedFrameKind::WantOps { operation_ids } => {
                wants += 1;
                wanted += operation_ids.as_slice().len();
            }
            other => panic!("the catch-up sent more than Space heads and WantOps: {other:?}"),
        }
    }
    eprintln!(
        "{tag}: {} Space ops, member session after {elapsed:?}: {heads} Space heads frames, \
         {wants} WantOps rounds naming {wanted} ids, {gained} ops admitted",
        space_ops(&owner, room).len()
    );
    assert!(
        heads >= 1 && (1..=3).contains(&wants),
        "{wants} WantOps rounds"
    );
    assert!(
        gained < 16,
        "only N's admission is new to X, not the history: {gained}"
    );
    assert!(
        !returning
            .app
            .scoped_room_runtime
            .catch_up_transient
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    assert!(
        matches!(
            *returning
                .app
                .scoped_room_runtime
                .catch_up_first
                .lock()
                .unwrap(),
            Some(RoomScopedFrameKind::VoiceStateRequest { .. })
        ),
        "the real writer must send its C0 voice control first"
    );
    assert!(
        governance::state(&returning.app, room)
            .unwrap()
            .is_member(newcomer.account_id())
    );
    assert!(
        returning
            .app
            .store()
            .peer_account_authority_stamp(returning.account_id(), newcomer.account_id())
            .unwrap()
            .has_governance()
    );
    newcomer
        .app
        .scoped_rooms()
        .send_text(
            &newcomer.device,
            room,
            channel,
            "N reaches X without the issuer",
            test_now_ms(),
        )
        .unwrap();
    wait_for(|| has_message_text(&returning, room, channel, "N reaches X without the issuer"))
        .await;
    new_runtime.shutdown().await.unwrap();
    returned.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn returning_member_learns_the_newcomer_without_the_issuer_and_receives_its_message() {
    tokio::time::timeout(
        Duration::from_secs(120),
        returning_member_scenario("17d", Scenario::default()),
    )
    .await
    .expect("bounded returning-member scenario");
}

#[tokio::test(start_paused = true)]
async fn returning_member_catches_up_in_a_space_with_a_long_governance_history() {
    tokio::time::timeout(
        Duration::from_secs(600),
        returning_member_scenario(
            "17f-big",
            Scenario {
                history: 300,
                ..Scenario::default()
            },
        ),
    )
    .await
    .expect("bounded big-Space scenario");
}

#[tokio::test(start_paused = true)]
async fn returning_member_with_an_offline_head_catches_up_in_a_long_history() {
    tokio::time::timeout(
        Duration::from_secs(600),
        returning_member_scenario(
            "17f-offline",
            Scenario {
                history: 300,
                offline_op: true,
                ..Scenario::default()
            },
        ),
    )
    .await
    .expect("bounded offline-head scenario");
}

#[tokio::test(start_paused = true)]
async fn fake_heads_lose_their_slots_and_do_not_stop_the_newcomer() {
    tokio::time::timeout(
        Duration::from_secs(120),
        returning_member_scenario(
            "17f-fake",
            Scenario {
                fake: 4,
                ..Scenario::default()
            },
        ),
    )
    .await
    .expect("bounded fake-heads scenario");
}

#[tokio::test(start_paused = true)]
async fn idle_strangers_and_a_transient_fault_do_not_block_the_newcomer() {
    tokio::time::timeout(
        Duration::from_secs(120),
        returning_member_scenario(
            "17f-idle",
            Scenario {
                idle: 4,
                transient: true,
                ..Scenario::default()
            },
        ),
    )
    .await
    .expect("bounded idle-stranger scenario");
}

/// A stranger advertising X's real missing Space heads gets Space heads and WantOps only, then
/// BUSY 5000. A small answer lands as the genuine governance it is; a large one lands nothing.
#[tokio::test(start_paused = true)]
async fn a_stranger_with_real_heads_gets_only_want_ops_and_more_than_the_bound_lands_nothing() {
    for new in [5, MAX_OPS + 44] {
        let owner = TestAccount::create("17f-heads-owner").await;
        let member = TestAccount::create("17f-heads-member").await;
        let stranger = TestAccount::create("17f-heads-stranger").await;
        let network = MemoryNetwork::new();
        let (room, channel, link) = owner_creates_space_with_history_and_join_link(
            &owner,
            RoomScopedJoinPolicy::OPEN,
            test_now_ms(),
        );
        let issuer = spawn_runtime(&owner, &network);
        let runtime = spawn_runtime(&member, &network);
        runtime
            .redeem_join_link(
                ScopedJoinLink::parse(&link.into_text().unwrap()).unwrap(),
                None,
                None,
            )
            .await
            .unwrap();
        wait_for(|| has_message_text(&member, room, channel, "before you joined")).await;
        runtime.shutdown().await.unwrap();
        issuer.shutdown().await.unwrap();
        author_invites(&owner, room, new, 0xa5);
        let before = space_ops(&member, room);
        let lacking: Vec<_> =
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
                .unwrap()
                .into_iter()
                .filter(|op| !before.contains(&op.unsigned.operation_id))
                .collect();
        assert_eq!(lacking.len(), new);
        let runtime = spawn_runtime(&member, &network);
        let (_link, mut send, mut recv) = stranger_stream(&stranger, &member, &network, room).await;
        write(&mut send, voice(room)).await.unwrap();
        for frame in
            crate::scoped_room::sync::heads_frames(owner.app.store(), authoring::space_scope(room))
                .unwrap()
        {
            write(&mut send, frame.kind).await.unwrap();
        }
        assert!(matches!(
            read_past_heads(room, &mut recv).await,
            RoomScopedFrameKind::WantOps { .. }
        ));
        for ops in lacking.chunks(32) {
            if write(&mut send, push(ops.to_vec())).await.is_err() {
                break;
            }
        }
        loop {
            match read_past_heads(room, &mut recv).await {
                RoomScopedFrameKind::WantOps { .. } => {}
                RoomScopedFrameKind::Close {
                    code: RoomScopedCloseCode::BUSY,
                    retry_after_ms: Some(5_000),
                } => break,
                other => panic!("{new}: X sent a stranger {other:?}"),
            }
        }
        send.shutdown().await.unwrap();
        settle().await;
        let after = space_ops(&member, room);
        if new <= MAX_OPS {
            assert_eq!(after, space_ops(&owner, room), "genuine governance lands");
        } else {
            assert_eq!(after, before, "past the bound nothing lands");
        }
        assert!(
            !governance::state(&member.app, room)
                .unwrap()
                .is_member(stranger.account_id())
        );
        assert!(
            !member
                .app
                .store()
                .peer_account_authority_stamp(member.account_id(), stranger.account_id())
                .unwrap()
                .has_governance()
        );
        runtime.shutdown().await.unwrap();
    }
}

/// Whether `peer` waits out a failed catch-up's cooldown at `account` in `room`.
fn cooling_down(account: &TestAccount, room: RoomId, peer: AccountId) -> bool {
    let book = account
        .app
        .scoped_room_runtime
        .join_catch_ups
        .0
        .lock()
        .unwrap();
    book.rooms
        .get(&room)
        .is_some_and(|room| room.failed.contains_key(&peer))
}

/// The owner's Space, which `member` joined before going offline; the owner is offline too.
/// Returns the Space and its join link's text.
async fn joined_then_offline(
    owner: &TestAccount,
    member: &TestAccount,
    network: &MemoryNetwork,
) -> (RoomId, String) {
    let (room, channel, link) = owner_creates_space_with_history_and_join_link(
        owner,
        RoomScopedJoinPolicy::OPEN,
        test_now_ms(),
    );
    let text = link.into_text().unwrap();
    let issuer = spawn_runtime(owner, network);
    let runtime = spawn_runtime(member, network);
    runtime
        .redeem_join_link(ScopedJoinLink::parse(&text).unwrap(), None, None)
        .await
        .unwrap();
    wait_for(|| has_message_text(member, room, channel, "before you joined")).await;
    runtime.shutdown().await.unwrap();
    issuer.shutdown().await.unwrap();
    (room, text)
}

/// M1: a stranger relaying operations whose author this device cannot resolve -- genuine here,
/// a forgery is no different -- gets BUSY 5000, and none of them waits in the pending buffer,
/// lands in the store or has a session ask for its author.
#[tokio::test(start_paused = true)]
async fn unknown_author_operations_are_refused_and_never_buffered() {
    let owner = TestAccount::create("17f-m1-owner").await;
    let member = TestAccount::create("17f-m1-member").await;
    let author = TestAccount::create("17f-m1-author").await;
    let stranger = TestAccount::create("17f-m1-stranger").await;
    let network = MemoryNetwork::new();
    let (room, text) = joined_then_offline(&owner, &member, &network).await;
    // `author` joins while the member is offline: its authority never reaches the member.
    let issuer = spawn_runtime(&owner, &network);
    let runtime = spawn_runtime(&author, &network);
    runtime
        .redeem_join_link(ScopedJoinLink::parse(&text).unwrap(), None, None)
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    issuer.shutdown().await.unwrap();
    let before = space_ops(&member, room);
    let lacking: Vec<_> =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
            .unwrap()
            .into_iter()
            .filter(|op| !before.contains(&op.unsigned.operation_id))
            .collect();
    assert!(
        lacking
            .iter()
            .any(|op| op.unsigned.id_body.author_account_id == author.account_id())
    );
    let runtime = spawn_runtime(&member, &network);
    let (_link, mut send, mut recv) = stranger_stream(&stranger, &member, &network, room).await;
    write(&mut send, voice(room)).await.unwrap();
    for frame in
        crate::scoped_room::sync::heads_frames(owner.app.store(), authoring::space_scope(room))
            .unwrap()
    {
        write(&mut send, frame.kind).await.unwrap();
    }
    assert!(matches!(
        read_past_heads(room, &mut recv).await,
        RoomScopedFrameKind::WantOps { .. }
    ));
    write(&mut send, push(lacking)).await.unwrap();
    assert!(matches!(
        read_past_heads(room, &mut recv).await,
        RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::BUSY,
            retry_after_ms: Some(5_000)
        }
    ));
    send.shutdown().await.unwrap();
    settle().await;
    assert!(member.app.scoped_room_runtime.pending_ids(room).is_empty());
    assert_eq!(space_ops(&member, room), before);
    assert!(
        member
            .app
            .scoped_rooms()
            .resolve_authority(room, author.account_id())
            .is_err()
    );
    assert!(cooling_down(&member, room, stranger.account_id()));
    runtime.shutdown().await.unwrap();
}

/// A slot-holding peer that delivers one verified operation and then nothing more is cut off
/// at the catch-up deadline, as Refused with the pair's cooldown.
#[tokio::test(start_paused = true)]
async fn a_slow_drip_peer_ends_at_the_deadline_with_a_cooldown() {
    let owner = TestAccount::create("17f-drip-owner").await;
    let member = TestAccount::create("17f-drip-member").await;
    let stranger = TestAccount::create("17f-drip-stranger").await;
    let network = MemoryNetwork::new();
    let (room, _) = joined_then_offline(&owner, &member, &network).await;
    author_invites(&owner, room, 2, 0xa5);
    let before = space_ops(&member, room);
    let ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room)).unwrap();
    let newest = ops
        .iter()
        .filter(|op| !before.contains(&op.unsigned.operation_id))
        .max_by_key(|op| op.unsigned.id_body.author_seq)
        .unwrap()
        .clone();
    let runtime = spawn_runtime(&member, &network);
    let (_link, mut send, mut recv) = stranger_stream(&stranger, &member, &network, room).await;
    write(&mut send, voice(room)).await.unwrap();
    write(&mut send, heads(room, vec![newest.unsigned.operation_id]))
        .await
        .unwrap();
    let start = tokio::time::Instant::now();
    assert!(matches!(
        read_past_heads(room, &mut recv).await,
        RoomScopedFrameKind::WantOps { .. }
    ));
    // The newest op verifies, so the slot is kept; its parent never comes.
    write(&mut send, push(vec![newest])).await.unwrap();
    let end = loop {
        match tokio::time::timeout(Duration::from_secs(2), read_past_heads(room, &mut recv)).await {
            Ok(RoomScopedFrameKind::WantOps { .. }) => {}
            Ok(other) => break other,
            Err(_) => drop(write(&mut send, voice(room)).await.unwrap()),
        }
    };
    assert!(matches!(
        end,
        RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::BUSY,
            retry_after_ms: Some(5_000)
        }
    ));
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_secs(9) && elapsed <= Duration::from_secs(11),
        "{elapsed:?}"
    );
    send.shutdown().await.unwrap();
    settle().await;
    assert_eq!(space_ops(&member, room), before);
    assert!(cooling_down(&member, room, stranger.account_id()));
    runtime.shutdown().await.unwrap();
}

/// The admission backstop: what a catch-up hands in and cannot settle at once is rejected,
/// never buffered, while a member's buffered operation waiting on it keeps waiting.
#[tokio::test(start_paused = true)]
async fn a_catch_up_admission_rejects_what_it_cannot_settle_and_keeps_others_waiting() {
    let owner = TestAccount::create("17f-backstop-owner").await;
    let member = TestAccount::create("17f-backstop-member").await;
    let network = MemoryNetwork::new();
    let (room, _) = joined_then_offline(&owner, &member, &network).await;
    author_invites(&owner, room, 3, 0xa5);
    let before = space_ops(&member, room);
    let mut chain: Vec<_> =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
            .unwrap()
            .into_iter()
            .filter(|op| !before.contains(&op.unsigned.operation_id))
            .collect();
    chain.sort_by_key(|op| op.unsigned.id_body.author_seq);
    let [_parent, settled_later, waiting] = <[_; 3]>::try_from(chain).unwrap();
    let rooms = member.app.scoped_rooms();
    // Y: a member's buffered entry, waiting on A.
    let report = rooms
        .import_operations(room, vec![waiting.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty());
    let y = waiting.unsigned.operation_id;
    assert_eq!(
        member.app.scoped_room_runtime.pending_ids(room),
        BTreeSet::from([y])
    );
    // A: handed by a catch-up while its own parent is missing.
    let a = settled_later.unsigned.operation_id;
    let report = rooms
        .for_catch_up(None)
        .admit_catch_up(room, owner.account_id(), vec![settled_later])
        .unwrap();
    assert!(report.admitted.is_empty());
    // The admission judged the whole buffer again: Y is still reported waiting, A is not.
    let reported: Vec<_> = report
        .pending
        .iter()
        .map(|pending| pending.operation_id)
        .collect();
    assert_eq!(reported, vec![y]);
    assert!(report.rejected.iter().any(|rejection| {
        rejection.operation_id == a
            && rejection.reason
                == crate::scoped_room::admission::ScopedAdmissionRejectReason::CatchUpUnsettled
    }));
    assert!(
        !report
            .rejected
            .iter()
            .any(|rejection| rejection.operation_id == y)
    );
    assert_eq!(
        member.app.scoped_room_runtime.pending_ids(room),
        BTreeSet::from([y])
    );
    assert_eq!(space_ops(&member, room), before);
}

#[tokio::test(start_paused = true)]
async fn strangers_and_invitees_get_busy_without_any_space_data_or_store_writes() {
    for invited in [false, true] {
        let owner = TestAccount::create("17d-stranger-owner").await;
        let stranger = TestAccount::create("17d-stranger").await;
        let network = MemoryNetwork::new();
        let now = test_now_ms();
        let (room, _, _) =
            owner_creates_space_with_history_and_join_link(&owner, RoomScopedJoinPolicy::OPEN, now);
        if invited {
            owner
                .app
                .scoped_rooms()
                .invite(&owner.device, room, stranger.account_id(), now + 100)
                .unwrap();
        }
        let before =
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
                .unwrap();
        let runtime = spawn_runtime(&owner, &network);
        let link = network
            .dialer(stranger.endpoint_id())
            .dial(
                hub_net::endpoint_addr_from_id(owner.endpoint_id()).unwrap(),
                ROOM_SCOPED_SESSION_ALPN,
            )
            .await
            .unwrap();
        let session = crate::scoped_room::scoped_session_initiate(
            &stranger.app,
            link.clone(),
            room,
            &stranger.device,
            now + 200,
        )
        .await
        .unwrap();
        let (mut send, mut recv) = crate::scoped_room::sync::establish_sync_stream(&link, &session)
            .await
            .unwrap();
        let topic = hub_core::room_scoped_session::derive_room_scoped_gossip_topic(
            &authoring::space_scope(room),
        )
        .unwrap()
        .unwrap();
        write(&mut send, RoomScopedFrameKind::VoiceStateRequest { topic })
            .await
            .unwrap();
        write(&mut send, heads(room, vec![])).await.unwrap();
        assert!(matches!(
            read(&mut recv).await,
            RoomScopedFrameKind::Close {
                code: RoomScopedCloseCode::BUSY,
                retry_after_ms: Some(5_000)
            }
        ));
        send.shutdown().await.unwrap();
        settle().await;
        assert_eq!(
            before,
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
                .unwrap()
        );
        assert!(
            !owner
                .app
                .store()
                .peer_account_authority_stamp(owner.account_id(), stranger.account_id())
                .unwrap()
                .has_governance()
        );
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn invalid_signatures_byte_bounds_and_missing_heads_leave_no_records() {
    for mode in ["signature", "bytes", "no_first_heads"] {
        let owner = TestAccount::create("17d-bounds-owner").await;
        let stranger = TestAccount::create("17d-bounds-stranger").await;
        let network = MemoryNetwork::new();
        let now = test_now_ms();
        let (room, _, _) =
            owner_creates_space_with_history_and_join_link(&owner, RoomScopedJoinPolicy::OPEN, now);
        let before =
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
                .unwrap();
        let runtime = spawn_runtime(&owner, &network);
        let link = network
            .dialer(stranger.endpoint_id())
            .dial(
                hub_net::endpoint_addr_from_id(owner.endpoint_id()).unwrap(),
                ROOM_SCOPED_SESSION_ALPN,
            )
            .await
            .unwrap();
        let session = crate::scoped_room::scoped_session_initiate(
            &stranger.app,
            link.clone(),
            room,
            &stranger.device,
            now + 200,
        )
        .await
        .unwrap();
        let (mut send, mut recv) = crate::scoped_room::sync::establish_sync_stream(&link, &session)
            .await
            .unwrap();
        let start = tokio::time::Instant::now();
        if mode == "bytes" || mode == "no_first_heads" {
            // Only a foreign scope is advertised; the responder must never answer it.
            let other = RoomId::from_bytes([0x92; 32]);
            let ids = (1..=32)
                .map(|n| RoomOperationId::from_bytes([n; 32]))
                .collect::<Vec<_>>();
            let mut bytes = write(&mut send, heads(other, ids.clone())).await.unwrap();
            if mode == "bytes" {
                while bytes <= 1024 * 1024 {
                    match write(&mut send, heads(other, ids.clone())).await {
                        Ok(n) => bytes += n,
                        Err(_) => break,
                    }
                }
                assert!(
                    bytes > 1024 * 1024,
                    "the byte bound, rather than the operation bound, must fire"
                );
            }
        } else {
            let op = {
                use hub_core::room_scoped_control::{
                    RoomScopedControlAction, RoomSpaceJoinPolicySetAction,
                };
                let control =
                    RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
                        version: WireVersion::new(),
                        policy: RoomScopedJoinPolicy::APPROVAL,
                        ext: Default::default(),
                    })
                    .unwrap();
                let authority = owner
                    .app
                    .scoped_rooms()
                    .local_account_authority(room)
                    .unwrap();
                let mut op = governance::sign(
                    &owner.app,
                    &owner.device,
                    authoring::space_scope(room),
                    &authority,
                    &control,
                    &[],
                    now + 300,
                )
                .unwrap();
                governance::discard_authored(&owner.app, room);
                op.device_signature = hub_core::wire::Ed25519Signature::from_bytes([9; 64]);
                op
            };
            write(&mut send, heads(room, vec![op.unsigned.operation_id]))
                .await
                .unwrap();
            assert!(matches!(
                read_past_heads(room, &mut recv).await,
                RoomScopedFrameKind::WantOps { .. }
            ));
            write(&mut send, push(vec![op])).await.unwrap();
        }
        assert!(
            matches!(
                read(&mut recv).await,
                RoomScopedFrameKind::Close {
                    code: RoomScopedCloseCode::BUSY,
                    retry_after_ms: Some(5_000)
                }
            ),
            "{mode}"
        );
        if mode == "no_first_heads" {
            assert!(start.elapsed() <= FIRST_HEADS_DEADLINE + Duration::from_millis(100));
        }
        send.shutdown().await.unwrap();
        settle().await;
        let after =
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
                .unwrap();
        assert_eq!(after, before);
        assert!(
            !owner
                .app
                .store()
                .peer_account_authority_stamp(owner.account_id(), stranger.account_id())
                .unwrap()
                .has_governance()
        );
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn a_held_handshake_authority_does_not_change_normal_resolution() {
    let owner = TestAccount::create("17e-resolution-owner").await;
    let peer = TestAccount::create("17e-resolution-peer").await;
    let (room, _, _) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::OPEN,
        test_now_ms(),
    );
    let authority = peer
        .app
        .scoped_rooms()
        .local_account_authority(room)
        .unwrap();
    owner.app.scoped_room_runtime.hold_unadmitted(authority);
    assert!(
        owner
            .app
            .scoped_room_runtime
            .held_unadmitted(room, peer.account_id())
            .is_some()
    );
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .resolve_authority(room, peer.account_id()),
        Err(crate::scoped_room::ScopedRoomError::AuthorityUnavailable { .. })
    ));
    assert!(
        !owner
            .app
            .store()
            .peer_account_authority_stamp(owner.account_id(), peer.account_id())
            .unwrap()
            .has_governance()
    );
    let held = owner
        .app
        .scoped_room_runtime
        .held_unadmitted(room, peer.account_id())
        .unwrap();
    let known = Arc::new(
        hub_room::AcceptedRoomAccountAuthority::new(
            room,
            peer.account_id(),
            held.commitment().clone(),
            held.governance_envelopes().to_vec(),
            held.historical_manifests().to_vec(),
        )
        .unwrap(),
    );
    owner
        .app
        .scoped_rooms()
        .register_account_authority(Arc::clone(&known));
    let scoped = owner.app.scoped_rooms().for_catch_up(Some(held));
    let resolved = scoped.resolve_authority(room, peer.account_id()).unwrap();
    assert!(
        Arc::ptr_eq(&resolved, &known),
        "explicit peer authority must never replace existing local knowledge"
    );
}

#[tokio::test(start_paused = true)]
async fn catch_up_failures_are_bounded_per_room_by_eviction_and_success_has_no_cooldown() {
    let book = CatchUps::default();
    let room = RoomId::from_bytes([1; 32]);
    let other = RoomId::from_bytes([2; 32]);
    let mut held = Vec::new();
    for n in 1..=4 {
        held.push(book.begin(room, AccountId::from_bytes([n; 32])).unwrap());
    }
    assert!(matches!(
        book.begin(room, AccountId::from_bytes([1; 32])),
        Err("pair_in_flight")
    ));
    assert!(matches!(
        book.begin(room, AccountId::from_bytes([5; 32])),
        Err("room_concurrency")
    ));
    drop(held.pop());
    assert!(matches!(
        book.begin(room, AccountId::from_bytes([4; 32])),
        Err("pair_cooldown")
    ));
    drop(book.begin(room, AccountId::from_bytes([5; 32])).unwrap());
    drop(held);
    for _ in 0..2 {
        let mut success = book.begin(room, AccountId::from_bytes([6; 32])).unwrap();
        success.cool_down = false;
    }
    assert_eq!(book.0.lock().unwrap().rooms[&room].failed.len(), 5);
    tokio::time::advance(Duration::from_millis(1)).await;
    let filler = |n: usize| {
        let mut id = [9; 32];
        id[..8].copy_from_slice(&(n as u64).to_le_bytes());
        AccountId::from_bytes(id)
    };
    for n in 0..MAX_PAIRS_PER_ROOM - 5 {
        drop(book.begin(room, filler(n)).unwrap());
    }
    // A full book still admits a new peer: the oldest failure makes room.
    let newcomer = book.begin(room, AccountId::from_bytes([6; 32])).unwrap();
    assert!(
        !book.0.lock().unwrap().rooms[&room]
            .failed
            .contains_key(&AccountId::from_bytes([1; 32]))
    );
    drop(newcomer);
    assert_eq!(
        book.0.lock().unwrap().rooms[&room].failed.len(),
        MAX_PAIRS_PER_ROOM
    );
    let mut other_success = book.begin(other, AccountId::from_bytes([6; 32])).unwrap();
    other_success.cool_down = false;
    drop(other_success);
    assert!(!book.0.lock().unwrap().rooms.contains_key(&other));
    tokio::time::advance(COOLDOWN - Duration::from_millis(1)).await;
    assert!(matches!(book.begin(room, filler(0)), Err("pair_cooldown")));
    tokio::time::advance(Duration::from_millis(1)).await;
    let mut success = book.begin(room, filler(0)).unwrap();
    success.cool_down = false;
    drop(success);
    assert!(book.0.lock().unwrap().rooms.is_empty());
}
