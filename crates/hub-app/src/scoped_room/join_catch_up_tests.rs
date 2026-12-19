use super::super::join_link_tests::{
    TestAccount, has_message_text, loopback_endpoint_hint,
    owner_creates_space_with_history_and_join_link, settle, spawn_runtime, test_now_ms, wait_for,
};
use super::super::session_runtime::SessionEnd;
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

#[path = "join_catch_up_tests/hidden_space_tests.rs"]
mod hidden_space_tests;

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
    /// Owner invites authored while X is offline, before N joins: X lacks them all.
    missed: usize,
    /// Another newcomer M joins while X is offline, before N, and is offline after: X must
    /// learn M's authority from N.
    intermediate: bool,
    /// The Space turns invite-only before X goes offline, and N joins by a target invite.
    invite_only: bool,
    /// N starts in X's 30 s catch-up cooldown, as after one refused attempt.
    cooled_down: bool,
    /// M, invited while X is online, accepts while X is offline, and the owner then defines
    /// a role resting on it: X's first attempt proves N genuine with that role, but finds the
    /// authority budget full for M, so everything new rests on what it cannot verify.
    proven_first: bool,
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
        missed,
        intermediate,
        invite_only,
        cooled_down,
        proven_first,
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
    if invite_only {
        owner
            .app
            .scoped_rooms()
            .set_join_policy(
                &owner.device,
                room,
                RoomScopedJoinPolicy::INVITE_ONLY,
                test_now_ms(),
            )
            .unwrap();
        wait_for(|| {
            governance::state(&returning.app, room)
                .unwrap()
                .join_policy()
                == RoomScopedJoinPolicy::INVITE_ONLY
        })
        .await;
    }
    let invited = if proven_first {
        let invited = TestAccount::create(&format!("{tag}-invited")).await;
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room, invited.account_id(), test_now_ms())
            .unwrap();
        let invite = ticket.invite_operation.unsigned.operation_id;
        wait_for(|| space_ops(&returning, room).contains(&invite)).await;
        Some((invited, ticket))
    } else {
        None
    };
    old.shutdown().await.unwrap(); // X is offline before N is admitted.
    if offline_op {
        author_invites(&returning, room, 1, 0x5a); // A head of X's that N lacks.
    }
    author_invites(&owner, room, missed, 0xb6);
    let earlier = if let Some((invited, ticket)) = invited {
        let runtime = spawn_runtime(&invited, &network);
        let ticket = crate::ScopedInviteTicket {
            issuer_endpoint_hint: Some(loopback_endpoint_hint(owner.endpoint_id())),
            ..ticket
        };
        assert_eq!(runtime.redeem_invite(ticket).await.unwrap(), room);
        wait_for(|| has_message_text(&invited, room, channel, "before you joined")).await;
        runtime.shutdown().await.unwrap(); // M is offline before N is admitted.
        owner
            .app
            .scoped_rooms()
            .define_role(
                &owner.device,
                room,
                "Proof",
                hub_core::room_permissions::RoomPermissions::INVITE,
                Default::default(),
                test_now_ms(),
            )
            .unwrap();
        Some(invited)
    } else if intermediate {
        let earlier = TestAccount::create(&format!("{tag}-earlier")).await;
        let runtime = spawn_runtime(&earlier, &network);
        runtime
            .redeem_join_link(ScopedJoinLink::parse(&text).unwrap(), None, None)
            .await
            .unwrap();
        wait_for(|| has_message_text(&earlier, room, channel, "before you joined")).await;
        runtime.shutdown().await.unwrap(); // M is offline before N is admitted.
        Some(earlier)
    } else {
        None
    };
    let new_runtime = spawn_runtime(&newcomer, &network);
    if invite_only {
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room, newcomer.account_id(), test_now_ms())
            .unwrap();
        let ticket = crate::ScopedInviteTicket {
            issuer_endpoint_hint: Some(loopback_endpoint_hint(owner.endpoint_id())),
            ..ticket
        };
        assert_eq!(new_runtime.redeem_invite(ticket).await.unwrap(), room);
    } else {
        assert_eq!(
            new_runtime
                .redeem_join_link(ScopedJoinLink::parse(&text).unwrap(), None, None)
                .await
                .unwrap(),
            ScopedJoinLinkRedemption::Joined(room)
        );
    }
    wait_for(|| {
        let rooms = newcomer.app.scoped_rooms();
        has_message_text(&newcomer, room, channel, "before you joined")
            && rooms
                .resolve_authority(room, returning.account_id())
                .is_ok()
            && earlier
                .as_ref()
                .is_none_or(|earlier| rooms.resolve_authority(room, earlier.account_id()).is_ok())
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
            drop(book);
            // The first-operation window ended it, not the catch-up's deadline.
            assert_eq!(
                ended_with(&returning, account),
                vec![(Recovered::Refused("no_verified_operation"), 5_000)]
            );
        }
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
    returning
        .app
        .scoped_room_runtime
        .catch_up_reception_full
        .store(proven_first, std::sync::atomic::Ordering::SeqCst);
    if cooled_down {
        let mut book = returning
            .app
            .scoped_room_runtime
            .join_catch_ups
            .0
            .lock()
            .unwrap();
        let room_book = book.rooms.entry(room).or_default();
        room_book
            .failed
            .insert(newcomer.account_id(), tokio::time::Instant::now());
    }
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
        // The paused clock jumps ahead while a loaded gate keeps the runtime busy, so time
        // only bounds the run; the recorded ends below prove every attempt asked BUSY 500.
        assert!(
            cooled_down || !cooling_down(&returning, room, newcomer.account_id()),
            "a newcomer's attempt must not end in a cooldown"
        );
        // A cooldown already running is waited out, then one BUSY hint: catch-up BUSY answers
        // never grow the dialer's general backoff.
        let bound = if cooled_down {
            COOLDOWN + Duration::from_secs(15)
        } else {
            COOLDOWN - Duration::from_secs(5)
        };
        assert!(
            start.elapsed() < bound,
            "a member must redial after BUSY 500, without waiting out a cooldown"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let elapsed = start.elapsed();
    let ends = ended_with(&returning, newcomer.account_id());
    assert!(
        ends.iter().all(|(recovered, retry_after_ms)| {
            let cooldown = cooled_down
                && *recovered == Recovered::Refused("pair_cooldown")
                && *retry_after_ms == 5_000;
            let proven = proven_first && *recovered == Recovered::Proven("unknown_author");
            cooldown
                || *retry_after_ms == 500
                    && (proven
                        || matches!(
                            recovered,
                            Recovered::Member | Recovered::Progress | Recovered::Transient
                        ))
        }),
        "every attempt of N's asks a redial in 500 ms: {ends:?}"
    );
    // N's runtime reaps each catch-up's BUSY as its session's end: each of the cooldown's long
    // ones counts toward its long BUSY run, whose waits double, the short ones not at all.
    let runs: Vec<_> = crate::scoped_room::session_runtime::LONG_BUSY_RUNS
        .lock()
        .unwrap()
        .iter()
        .filter(|(account, at, _, _)| (*account, *at) == (newcomer.account_id(), room))
        .map(|(_, _, end, streak)| (*end, *streak))
        .collect();
    let refusals = ends
        .iter()
        .filter(|(recovered, _)| matches!(recovered, Recovered::Refused(_)))
        .count();
    if cooled_down {
        assert!(refusals >= 1, "{ends:?}");
        let busy_ends = runs
            .iter()
            .filter(|(end, _)| matches!(end, SessionEnd::Busy(_)))
            .count();
        assert!(
            runs.iter()
                .all(|(_, streak)| usize::try_from(*streak).unwrap_or(usize::MAX) <= busy_ends),
            "a long BUSY run never counts more ends than the BUSY ends it saw: \
             {runs:?}, {ends:?}"
        );
        assert!(runs.iter().any(|(_, streak)| *streak >= 1), "{runs:?}");
    } else {
        assert!(runs.iter().all(|(_, streak)| *streak == 0), "{runs:?}");
    }
    assert_eq!(
        ends.last().map(|(recovered, _)| *recovered),
        Some(Recovered::Member)
    );
    assert_eq!(
        ends.iter()
            .filter(|(recovered, _)| *recovered == Recovered::Transient)
            .count(),
        usize::from(transient)
    );
    let gained = space_ops(&returning, room).difference(&held_before).count();
    let sent = returning
        .app
        .scoped_room_runtime
        .catch_up_sent
        .lock()
        .unwrap()
        .clone();
    let space = authoring::space_scope(room);
    let (mut heads, mut wants, mut wanted, mut authorities) = (0, 0, 0, Vec::new());
    for kind in &sent {
        match kind {
            RoomScopedFrameKind::Heads { scope, .. } if *scope == space => heads += 1,
            RoomScopedFrameKind::WantOps { operation_ids } => {
                wants += 1;
                wanted += operation_ids.as_slice().len();
            }
            RoomScopedFrameKind::AuthorityRequest { account_id, .. } => {
                authorities.push(*account_id);
            }
            other => panic!("the catch-up sent more than Space heads and WantOps: {other:?}"),
        }
    }
    // Only an author X never met is asked about, once an attempt.
    let mut unknown: Vec<_> = earlier.iter().map(TestAccount::account_id).collect();
    if proven_first {
        unknown.extend(unknown.clone());
        assert_eq!(
            ends.iter()
                .filter(|(recovered, _)| matches!(recovered, Recovered::Proven(_)))
                .count(),
            1,
            "{ends:?}"
        );
    }
    assert_eq!(authorities, unknown);
    eprintln!(
        "{tag}: {} Space ops, member session after {elapsed:?}: {heads} Space heads frames, \
         {wants} WantOps rounds naming {wanted} ids, {gained} ops admitted",
        space_ops(&owner, room).len()
    );
    assert!(
        // An invite-only Space sends its heads only after the newcomer's proof, which a
        // single answer may complete the catch-up with.
        heads >= usize::from(!invite_only) && (wants >= 1 && (missed > 0 || wants <= 3)),
        "{wants} WantOps rounds"
    );
    assert!(
        gained >= missed && gained < missed + 16,
        "only the missed operations and N's admission are new to X, not the history: {gained}"
    );
    if let Some(earlier) = &earlier {
        // M became a member at X, so the authority fetched for it is kept.
        assert!(
            governance::state(&returning.app, room)
                .unwrap()
                .is_member(earlier.account_id())
        );
        assert!(
            returning
                .app
                .store()
                .peer_account_authority_stamp(returning.account_id(), earlier.account_id())
                .unwrap()
                .has_governance()
        );
    }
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
/// BUSY 500 once genuine governance landed. Past the bound an attempt lands the oldest,
/// causally complete part, and the next attempt the rest (G3-01).
#[tokio::test(start_paused = true)]
async fn a_stranger_with_real_heads_gets_only_want_ops_and_lands_the_gap_in_bounded_parts() {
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
        let mut lacking: Vec<_> =
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
                .unwrap()
                .into_iter()
                .filter(|op| !before.contains(&op.unsigned.operation_id))
                .collect();
        assert_eq!(lacking.len(), new);
        // Oldest first, as a member answers.
        lacking.sort_by_key(|op| op.unsigned.id_body.author_seq);
        let runtime = spawn_runtime(&member, &network);
        for attempt in 0..2 {
            let (_link, mut send, mut recv) =
                stranger_stream(&stranger, &member, &network, room).await;
            write(&mut send, voice(room)).await.unwrap();
            for frame in crate::scoped_room::sync::heads_frames(
                owner.app.store(),
                authoring::space_scope(room),
            )
            .unwrap()
            {
                write(&mut send, frame.kind).await.unwrap();
            }
            assert!(matches!(
                read_past_heads(room, &mut recv).await,
                RoomScopedFrameKind::WantOps { .. }
            ));
            let held = space_ops(&member, room);
            let rest: Vec<_> = lacking
                .iter()
                .filter(|op| !held.contains(&op.unsigned.operation_id))
                .cloned()
                .collect();
            for ops in rest.chunks(32) {
                if write(&mut send, push(ops.to_vec())).await.is_err() {
                    break;
                }
            }
            loop {
                match read_past_heads(room, &mut recv).await {
                    RoomScopedFrameKind::WantOps { .. } => {}
                    RoomScopedFrameKind::Close {
                        code: RoomScopedCloseCode::BUSY,
                        retry_after_ms: Some(500),
                    } => break,
                    other => panic!("{new}/{attempt}: X sent a stranger {other:?}"),
                }
            }
            send.shutdown().await.unwrap();
            settle().await;
            let after = space_ops(&member, room);
            let expected: BTreeSet<_> = rest
                .iter()
                .take(MAX_OPS)
                .map(|op| op.unsigned.operation_id)
                .collect();
            // What landed of the stranger's is the oldest part, whole; the member may add its
            // own on admitting it.
            let landed: BTreeSet<_> = after.difference(&held).copied().collect();
            let offered: BTreeSet<_> = rest.iter().map(|op| op.unsigned.operation_id).collect();
            assert_eq!(
                landed
                    .intersection(&offered)
                    .copied()
                    .collect::<BTreeSet<_>>(),
                expected,
                "{new}/{attempt}"
            );
            assert!(
                !cooling_down(&member, room, stranger.account_id()),
                "progress records no cooldown"
            );
            assert_eq!(
                ended_with(&member, stranger.account_id()).last(),
                Some(&(Recovered::Progress, 500)),
                "{new}/{attempt}"
            );
            if space_ops(&owner, room).is_subset(&after) {
                break;
            }
        }
        assert!(
            space_ops(&owner, room).is_subset(&space_ops(&member, room)),
            "{new}: the whole gap landed"
        );
        assert!(member.app.scoped_room_runtime.pending_ids(room).is_empty());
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

/// How `account`'s catch-ups with `peer` ended: each outcome and the BUSY delay its close named.
fn ended_with(account: &TestAccount, peer: AccountId) -> Vec<(Recovered, u32)> {
    account
        .app
        .scoped_room_runtime
        .catch_up_ended
        .lock()
        .unwrap()
        .iter()
        .filter(|(ended, _, _)| *ended == peer)
        .map(|(_, recovered, retry_after_ms)| (*recovered, *retry_after_ms))
        .collect()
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

/// M1 and G3-03: a stranger relaying operations whose author this device cannot resolve --
/// genuine here, a forgery is no different -- is asked that author's authority, once; when it
/// has none, those operations are rejected: none waits in the pending buffer or lands in the
/// store, and no authority is kept. What it brought by known authors still lands.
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
    let by_author: BTreeSet<_> = lacking
        .iter()
        .filter(|op| op.unsigned.id_body.author_account_id == author.account_id())
        .map(|op| op.unsigned.operation_id)
        .collect();
    assert!(!by_author.is_empty());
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
    let mut asked = 0;
    let end = loop {
        match read_past_heads(room, &mut recv).await {
            RoomScopedFrameKind::WantOps { .. } => {}
            RoomScopedFrameKind::AuthorityRequest { account_id, nonce } => {
                assert_eq!(account_id, author.account_id());
                asked += 1;
                let unavailable = RoomScopedFrameKind::AuthorityUnavailable { account_id, nonce };
                write(&mut send, unavailable).await.unwrap();
            }
            other => break other,
        }
    };
    assert_eq!(asked, 1);
    assert!(matches!(
        end,
        RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::BUSY,
            ..
        }
    ));
    send.shutdown().await.unwrap();
    settle().await;
    assert!(member.app.scoped_room_runtime.pending_ids(room).is_empty());
    assert!(
        space_ops(&member, room).is_disjoint(&by_author),
        "no operation of the unknown author lands"
    );
    assert!(
        member
            .app
            .scoped_rooms()
            .resolve_authority(room, author.account_id())
            .is_err()
    );
    assert!(
        !member
            .app
            .store()
            .peer_account_authority_stamp(member.account_id(), author.account_id())
            .unwrap()
            .has_governance()
    );
    runtime.shutdown().await.unwrap();
}

/// A first attempt that proved N genuine but could not finish -- the authority budget was
/// full for the author everything new rests on -- records no cooldown and asks BUSY 500: the
/// second attempt makes N a member at once.
#[tokio::test(start_paused = true)]
async fn a_proven_newcomer_whose_attempt_fails_retries_at_once() {
    tokio::time::timeout(
        Duration::from_secs(120),
        returning_member_scenario(
            "proven-first",
            Scenario {
                proven_first: true,
                ..Scenario::default()
            },
        ),
    )
    .await
    .expect("bounded proven-first scenario");
}

/// SF-A: a newcomer already in X's cooldown is turned away until it ends, its long BUSY ends
/// counted once, and reaches X just after it, never held off by a long floor.
#[tokio::test(start_paused = true)]
async fn a_newcomer_in_a_cooldown_reaches_the_member_when_it_ends() {
    tokio::time::timeout(
        Duration::from_secs(300),
        returning_member_scenario(
            "sf-a-cooldown",
            Scenario {
                cooled_down: true,
                ..Scenario::default()
            },
        ),
    )
    .await
    .expect("bounded cooldown scenario");
}

#[tokio::test(start_paused = true)]
async fn returning_member_crosses_a_missed_gap_longer_than_one_attempt() {
    tokio::time::timeout(
        Duration::from_secs(600),
        returning_member_scenario(
            "g3-01-gap",
            Scenario {
                missed: MAX_OPS + 50,
                ..Scenario::default()
            },
        ),
    )
    .await
    .expect("bounded long-gap scenario");
}

#[tokio::test(start_paused = true)]
async fn returning_member_learns_an_offline_intermediate_newcomers_authority_from_the_newcomer() {
    tokio::time::timeout(
        Duration::from_secs(120),
        returning_member_scenario(
            "g3-03-intermediate",
            Scenario {
                intermediate: true,
                ..Scenario::default()
            },
        ),
    )
    .await
    .expect("bounded intermediate-newcomer scenario");
}

#[tokio::test(start_paused = true)]
async fn returning_member_learns_an_invited_newcomer_in_an_invite_only_space() {
    tokio::time::timeout(
        Duration::from_secs(120),
        returning_member_scenario(
            "g3-04-invite-only",
            Scenario {
                invite_only: true,
                ..Scenario::default()
            },
        ),
    )
    .await
    .expect("bounded invite-only scenario");
}

/// SF1: operations a stranger signed itself verify, but their author has no standing in the
/// Space this device knows of it -- here one the stranger made up, which this device does not
/// know at all -- so they keep no catch-up slot: the first-operation window ends the attempt.
#[tokio::test(start_paused = true)]
async fn a_strangers_self_signed_operations_keep_no_slot() {
    let owner = TestAccount::create("sf1-owner").await;
    let stranger = TestAccount::create("sf1-stranger").await;
    let network = MemoryNetwork::new();
    owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::OPEN,
        test_now_ms(),
    );
    let (room, _, _) = owner_creates_space_with_history_and_join_link(
        &stranger,
        RoomScopedJoinPolicy::OPEN,
        test_now_ms(),
    );
    author_invites(&stranger, room, 2, 0x5b);
    // The newest rests on an older one, which the owner is never sent.
    let newest =
        authoring::fetch_scope_operations(stranger.app.store(), authoring::space_scope(room))
            .unwrap()
            .into_iter()
            .max_by_key(|op| op.unsigned.id_body.author_seq)
            .unwrap();
    let runtime = spawn_runtime(&owner, &network);
    let (_link, mut send, mut recv) = stranger_stream(&stranger, &owner, &network, room).await;
    write(&mut send, voice(room)).await.unwrap();
    write(&mut send, heads(room, vec![newest.unsigned.operation_id]))
        .await
        .unwrap();
    assert!(matches!(
        read(&mut recv).await,
        RoomScopedFrameKind::WantOps { .. }
    ));
    write(&mut send, push(vec![newest])).await.unwrap();
    let end = loop {
        match read(&mut recv).await {
            RoomScopedFrameKind::WantOps { .. } => {}
            other => break other,
        }
    };
    assert!(matches!(
        end,
        RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::BUSY,
            retry_after_ms: Some(5_000)
        }
    ));
    // The first-operation window, not the deadline, ended it.
    assert_eq!(
        ended_with(&owner, stranger.account_id()),
        vec![(Recovered::Refused("no_verified_operation"), 5_000)]
    );
    send.shutdown().await.unwrap();
    settle().await;
    assert!(space_ops(&owner, room).is_empty());
    assert!(cooling_down(&owner, room, stranger.account_id()));
    runtime.shutdown().await.unwrap();
}

/// Swarm regression (mirror-smoke s8): a newcomer whose join session ended before any history
/// reached it holds nothing of the Space, and the member it joined through dials it as a
/// member. Both must sync within seconds, both ways.
#[tokio::test(start_paused = true)]
async fn a_newcomer_holding_nothing_yet_syncs_with_the_member_it_joined_through() {
    newcomer_holding_nothing_yet(false).await;
}

/// The same newcomer, with a member that dials nobody: the newcomer redials the device it
/// joined through itself and syncs within seconds, both ways.
#[tokio::test(start_paused = true)]
async fn a_newcomer_holding_nothing_yet_redials_the_member_it_joined_through() {
    newcomer_holding_nothing_yet(true).await;
}

async fn newcomer_holding_nothing_yet(passive_member: bool) {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    let owner = TestAccount::create("fresh-owner").await;
    let member = TestAccount::create("fresh-member").await;
    let newcomer = TestAccount::create("fresh-newcomer").await;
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
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room, newcomer.account_id(), test_now_ms())
        .unwrap();
    let invite = ticket.invite_operation.unsigned.operation_id;
    wait_for(|| space_ops(&member, room).contains(&invite)).await;
    runtime.shutdown().await.unwrap();
    issuer.shutdown().await.unwrap(); // The owner stays offline from here on.

    // The newcomer joins through the member, and its session ends before any history came.
    let raw = MemoryNetwork::new();
    let listener = raw.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN);
    let dialer = raw.dialer(newcomer.endpoint_id());
    let (dialed, accepted) = tokio::join!(
        dialer.dial(
            hub_net::endpoint_addr_from_id(member.endpoint_id()).unwrap(),
            ROOM_SCOPED_SESSION_ALPN
        ),
        listener.accept()
    );
    let (dialed, accepted) = (dialed.unwrap(), accepted.unwrap());
    let now = test_now_ms();
    let (initiated, answered) = tokio::join!(
        crate::scoped_room::scoped_session_initiate(
            &newcomer.app,
            Arc::clone(&dialed),
            room,
            &newcomer.device,
            now
        ),
        crate::scoped_room::scoped_session_accept(
            &member.app,
            Arc::clone(&accepted),
            &member.device,
            now
        ),
    );
    let (joined, admitted) = tokio::join!(
        crate::scoped_room::establish_and_join_scoped_session(
            Arc::clone(&newcomer.app),
            dialed,
            initiated.unwrap(),
            Arc::clone(&newcomer.device),
            Some(&ticket),
            now,
        ),
        crate::scoped_room::establish_and_join_scoped_session(
            Arc::clone(&member.app),
            accepted,
            answered.unwrap(),
            Arc::clone(&member.device),
            None,
            now,
        ),
    );
    joined.unwrap().abort();
    admitted.unwrap().abort();
    drop(listener);
    settle().await;
    assert!(
        governance::state(&member.app, room)
            .unwrap()
            .is_member(newcomer.account_id())
    );
    assert!(
        governance::state(&newcomer.app, room)
            .unwrap()
            .genesis_operation_id()
            .is_none(),
        "the newcomer holds nothing of the Space yet"
    );

    let network = MemoryNetwork::new();
    let member_runtime = if passive_member {
        ScopedRoomSessionRuntime::spawn_with_fanout(
            Arc::clone(&member.app),
            member.identity,
            Arc::clone(&member.device),
            network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>,
            network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
                as Arc<dyn ScopedListener>,
            crate::scoped_room::session_runtime::ScopedSessionFanout {
                outbound_target_per_room: 0,
                inbound_limit_per_room: 15,
            },
        )
    } else {
        spawn_runtime(&member, &network)
    };
    let newcomer_runtime = spawn_runtime(&newcomer, &network);
    let start = tokio::time::Instant::now();
    wait_for(|| {
        has_message_text(&newcomer, room, channel, "before you joined")
            && governance::state(&newcomer.app, room)
                .is_ok_and(|state| state.is_member(member.account_id()))
    })
    .await;
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "the newcomer learns the Space within seconds: {:?}",
        start.elapsed()
    );
    for (from, to, text) in [
        (&newcomer, &member, "from the newcomer"),
        (&member, &newcomer, "from the member"),
    ] {
        from.app
            .scoped_rooms()
            .send_text(&from.device, room, channel, text, test_now_ms())
            .unwrap();
        wait_for(|| has_message_text(to, room, channel, text)).await;
    }
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
    member_runtime.shutdown().await.unwrap();
    newcomer_runtime.shutdown().await.unwrap();
}

/// SF-2: a banned account still signs Space governance that verifies and is new to this device,
/// but it is no current member: a stranger relaying it keeps no slot past the first-operation
/// window and never gets a likely member's answer.
#[tokio::test(start_paused = true)]
async fn a_banned_accounts_operations_keep_no_slot() {
    use hub_core::room_permissions::RoomPermissions;
    let owner = TestAccount::create("sf2-owner").await;
    let banned = TestAccount::create("sf2-banned").await;
    let stranger = TestAccount::create("sf2-stranger").await;
    let network = MemoryNetwork::new();
    let (room, _) = joined_then_offline(&owner, &banned, &network).await;
    let rooms = owner.app.scoped_rooms();
    let role = rooms
        .define_role(
            &owner.device,
            room,
            "Stewards",
            RoomPermissions::MANAGE_ROLES,
            Default::default(),
            test_now_ms(),
        )
        .unwrap();
    rooms
        .assign_role(
            &owner.device,
            room,
            role,
            banned.account_id(),
            test_now_ms(),
        )
        .unwrap();
    // The banned account learns its role, then signs two roles of its own the owner never sees.
    banned
        .app
        .scoped_rooms()
        .import_operations(
            room,
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
                .unwrap(),
            Vec::new(),
        )
        .unwrap();
    for name in ["First", "Second"] {
        banned
            .app
            .scoped_rooms()
            .define_role(
                &banned.device,
                room,
                name,
                RoomPermissions::NONE,
                Default::default(),
                test_now_ms(),
            )
            .unwrap();
    }
    rooms
        .ban_member(
            &owner.device,
            room,
            banned.account_id(),
            None,
            test_now_ms(),
        )
        .unwrap();
    let held = space_ops(&owner, room);
    let newest =
        authoring::fetch_scope_operations(banned.app.store(), authoring::space_scope(room))
            .unwrap()
            .into_iter()
            .filter(|op| {
                op.unsigned.id_body.author_account_id == banned.account_id()
                    && !held.contains(&op.unsigned.operation_id)
            })
            .max_by_key(|op| op.unsigned.id_body.author_seq)
            .unwrap();
    let runtime = spawn_runtime(&owner, &network);
    let (_link, mut send, mut recv) = stranger_stream(&stranger, &owner, &network, room).await;
    write(&mut send, voice(room)).await.unwrap();
    write(&mut send, heads(room, vec![newest.unsigned.operation_id]))
        .await
        .unwrap();
    assert!(matches!(
        read_past_heads(room, &mut recv).await,
        RoomScopedFrameKind::WantOps { .. }
    ));
    // Its parent, the banned account's other role, never comes.
    write(&mut send, push(vec![newest])).await.unwrap();
    let end = loop {
        match read_past_heads(room, &mut recv).await {
            RoomScopedFrameKind::WantOps { .. } => {}
            other => break other,
        }
    };
    assert!(matches!(
        end,
        RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::BUSY,
            retry_after_ms: Some(5_000)
        }
    ));
    assert_eq!(
        ended_with(&owner, stranger.account_id()),
        vec![(Recovered::Refused("no_verified_operation"), 5_000)]
    );
    send.shutdown().await.unwrap();
    settle().await;
    assert_eq!(space_ops(&owner, room), held);
    assert!(cooling_down(&owner, room, stranger.account_id()));
    runtime.shutdown().await.unwrap();
}

/// SF-1: a just-joined Space waives the proof for the issuer it was joined through alone, and
/// only while this device holds nothing of it. Once its genesis is held, even that issuer --
/// and anyone else at any time -- naming a head gets WantOps, never a Heads frame, then BUSY 5000.
#[tokio::test(start_paused = true)]
async fn a_fresh_join_waives_the_proof_for_its_issuer_alone_and_only_while_empty() {
    crate::scoped_room::test_support::bounded_session(check_issuer_proof()).await;
}

async fn check_issuer_proof() {
    for holds_genesis in [true, false] {
        let owner = TestAccount::create("sf1-fresh-owner").await;
        let fresh = TestAccount::create("sf1-fresh-device").await;
        let issuer = TestAccount::create("sf1-fresh-issuer").await;
        let stranger = TestAccount::create("sf1-fresh-stranger").await;
        let network = MemoryNetwork::new();
        let (room, _, _) = owner_creates_space_with_history_and_join_link(
            &owner,
            RoomScopedJoinPolicy::OPEN,
            test_now_ms(),
        );
        owner
            .app
            .scoped_rooms()
            .set_join_policy(
                &owner.device,
                room,
                RoomScopedJoinPolicy::INVITE_ONLY,
                test_now_ms(),
            )
            .unwrap();
        // The device that "just joined": the owner itself when it holds the genesis, else a
        // device that holds nothing of the Space, joined through someone else.
        let (device, recorded) = if holds_genesis {
            (&owner, stranger.account_id())
        } else {
            (&fresh, issuer.account_id())
        };
        device
            .app
            .scoped_room_runtime
            .note_joining(room, recorded, issuer.endpoint_id());
        let runtime = spawn_runtime(device, &network);
        let (_link, mut send, mut recv) = stranger_stream(&stranger, device, &network, room).await;
        write(&mut send, voice(room)).await.unwrap();
        let head = RoomOperationId::from_bytes([0x72; 32]);
        write(&mut send, heads(room, vec![head])).await.unwrap();
        let mut requested = false;
        let end = loop {
            match read(&mut recv).await {
                RoomScopedFrameKind::WantOps { .. } => requested = true,
                RoomScopedFrameKind::Heads { .. } => {
                    panic!("X waived the proof (holds genesis: {holds_genesis})")
                }
                other => break other,
            }
        };
        assert!(requested, "the stranger must first be asked for proof");
        assert!(
            matches!(
                end,
                RoomScopedFrameKind::Close {
                    code: RoomScopedCloseCode::BUSY,
                    retry_after_ms: Some(5_000)
                }
            ),
            "{holds_genesis}: {end:?}"
        );
        send.shutdown().await.unwrap();
        runtime.shutdown().await.unwrap();
    }
}

/// G3-04: an invite-only stranger learns nothing of this device's frontier or holdings from
/// heads alone. A head this device holds is asked for as an unknown one is, in a known Space as
/// in an unknown room; a replayed invite -- every ticket carries one -- unlocks nothing; a held
/// genuine operation by an author with standing unlocks the frontier round, yet keeps no slot.
#[tokio::test(start_paused = true)]
async fn an_invite_only_stranger_gets_heads_only_after_pushing_genuine_governance() {
    // (head this device holds, what the stranger replays, an unknown room)
    let cases = [
        (false, None, false),
        (false, None, true),
        (true, None, false),
        (true, Some("invite"), false),
        (true, Some("invite"), true),
        (true, Some("genesis"), false),
    ];
    for (real_head, replay, unknown_room) in cases {
        let case = format!("real head: {real_head}, replay: {replay:?}, unknown: {unknown_room}");
        let owner = TestAccount::create("g3-04-prove-owner").await;
        let stranger = TestAccount::create("g3-04-prove-stranger").await;
        let network = MemoryNetwork::new();
        let (room, _, _) = owner_creates_space_with_history_and_join_link(
            &owner,
            RoomScopedJoinPolicy::OPEN,
            test_now_ms(),
        );
        owner
            .app
            .scoped_rooms()
            .set_join_policy(
                &owner.device,
                room,
                RoomScopedJoinPolicy::INVITE_ONLY,
                test_now_ms(),
            )
            .unwrap();
        // A ticket of a Space the owner does not know, by an inviter it never met, for the
        // unknown room; else one of the owner's own.
        let third = TestAccount::create("g3-04-prove-third").await;
        let (issuer, ticket_room) = if unknown_room && real_head {
            let (third_room, _, _) = owner_creates_space_with_history_and_join_link(
                &third,
                RoomScopedJoinPolicy::OPEN,
                test_now_ms(),
            );
            (&third, third_room)
        } else {
            (&owner, room)
        };
        // What a ticket hands anyone who sees it.
        let ticket = issuer
            .app
            .scoped_rooms()
            .invite(
                &issuer.device,
                ticket_room,
                stranger.account_id(),
                test_now_ms(),
            )
            .unwrap();
        issuer
            .app
            .scoped_rooms()
            .cancel_invite(
                &issuer.device,
                ticket_room,
                ticket.invite_operation.unsigned.operation_id,
                test_now_ms(),
            )
            .unwrap();
        let ops =
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room))
                .unwrap();
        let genesis = ops
            .iter()
            .min_by_key(|op| op.unsigned.id_body.author_seq)
            .unwrap()
            .clone();
        let before = space_ops(&owner, room);
        let runtime = spawn_runtime(&owner, &network);
        let dialed = match (unknown_room, real_head) {
            (true, true) => ticket_room,
            (true, false) => RoomId::from_bytes([0x5e; 32]),
            (false, _) => room,
        };
        let (_link, mut send, mut recv) =
            stranger_stream(&stranger, &owner, &network, dialed).await;
        write(&mut send, voice(dialed)).await.unwrap();
        let head = if real_head {
            ticket.invite_operation.unsigned.operation_id
        } else {
            RoomOperationId::from_bytes([0x71; 32])
        };
        write(&mut send, heads(dialed, vec![head])).await.unwrap();
        let (mut wants, mut frontier) = (0, 0);
        let end = loop {
            match read(&mut recv).await {
                RoomScopedFrameKind::WantOps { operation_ids } => {
                    assert!(operation_ids.as_slice().contains(&head), "{case}");
                    wants += 1;
                    let replayed = match replay {
                        Some("invite") => Some(ticket.invite_operation.clone()),
                        Some(_) => Some(genesis.clone()),
                        None => None,
                    };
                    if let (1, Some(op)) = (wants, replayed) {
                        write(&mut send, push(vec![op])).await.unwrap();
                    }
                }
                RoomScopedFrameKind::Heads { scope, .. } => {
                    assert_eq!(
                        replay,
                        Some("genesis"),
                        "X sent its heads before a proof: {case}"
                    );
                    assert_eq!(scope, authoring::space_scope(room));
                    frontier += 1;
                }
                // It would show which authors this device lacks, so which Space it knows.
                RoomScopedFrameKind::AuthorityRequest { .. } => {
                    panic!("X asked an unproven peer for an authority: {case}")
                }
                other => break other,
            }
        };
        assert!(wants >= 1, "{case}");
        assert_eq!(replay == Some("genesis"), frontier > 0, "{case}");
        // The first-operation window ends every one, a known Space as an unknown room; a
        // replayed invite that was all it was asked for ends it at once, as complete.
        let reason = if replay == Some("invite") {
            "no_new_operations"
        } else {
            "no_verified_operation"
        };
        assert_eq!(
            ended_with(&owner, stranger.account_id()),
            vec![(Recovered::Refused(reason), 5_000)],
            "{case}"
        );
        assert!(matches!(
            end,
            RoomScopedFrameKind::Close {
                code: RoomScopedCloseCode::BUSY,
                retry_after_ms: Some(5_000)
            }
        ));
        send.shutdown().await.unwrap();
        settle().await;
        assert_eq!(space_ops(&owner, room), before);
        assert!(cooling_down(&owner, dialed, stranger.account_id()));
        runtime.shutdown().await.unwrap();
    }
}

/// G3-04: in an invite-only Space, an account that never joined passes the handshake into
/// the catch-up alone: a join-link request is refused UNAUTHORIZED, a member opening with no
/// new heads gets BUSY 5000, and neither leaves a record.
#[tokio::test(start_paused = true)]
async fn invite_only_strangers_reach_only_the_catch_up() {
    for (join_link, unknown_room) in [(true, false), (false, false), (true, true), (false, true)] {
        let owner = TestAccount::create("g3-04-owner").await;
        let stranger = TestAccount::create("g3-04-stranger").await;
        let network = MemoryNetwork::new();
        let (room, _, _) = owner_creates_space_with_history_and_join_link(
            &owner,
            RoomScopedJoinPolicy::OPEN,
            test_now_ms(),
        );
        owner
            .app
            .scoped_rooms()
            .set_join_policy(
                &owner.device,
                room,
                RoomScopedJoinPolicy::INVITE_ONLY,
                test_now_ms(),
            )
            .unwrap();
        let before = space_ops(&owner, room);
        let runtime = spawn_runtime(&owner, &network);
        // A Space the owner does not know answers exactly as its invite-only one.
        let dialed = if unknown_room {
            RoomId::from_bytes([0x5d; 32])
        } else {
            room
        };
        let (_link, mut send, mut recv) =
            stranger_stream(&stranger, &owner, &network, dialed).await;
        let expected = if join_link {
            let request = RoomScopedFrameKind::JoinLinkRequest {
                display_name: None,
                ext: Default::default(),
            };
            write(&mut send, request).await.unwrap();
            (RoomScopedCloseCode::UNAUTHORIZED, None)
        } else {
            write(&mut send, voice(dialed)).await.unwrap();
            write(&mut send, heads(dialed, vec![])).await.unwrap();
            (RoomScopedCloseCode::BUSY, Some(5_000))
        };
        match read(&mut recv).await {
            RoomScopedFrameKind::Close {
                code,
                retry_after_ms,
            } => assert_eq!(
                (code, retry_after_ms),
                expected,
                "join link: {join_link}, unknown room: {unknown_room}"
            ),
            other => panic!("X sent an invite-only stranger {other:?}"),
        }
        send.shutdown().await.unwrap();
        settle().await;
        assert_eq!(space_ops(&owner, room), before);
        assert!(
            owner
                .app
                .scoped_rooms()
                .pending_join_requests(room, test_now_ms())
                .unwrap()
                .is_empty()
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

/// A slot-holding peer that delivers one genuine new operation and then nothing more is cut
/// off at the catch-up deadline. Its proof makes it a likely member: BUSY 500, no cooldown,
/// until it ended so [`MAX_SOON_IN_A_ROW`] times with no progress.
#[tokio::test(start_paused = true)]
async fn a_slow_drip_peer_is_proven_three_times_then_cooled_down() {
    let owner = TestAccount::create("17f-drip-owner").await;
    let member = TestAccount::create("17f-drip-member").await;
    let stranger = TestAccount::create("17f-drip-stranger").await;
    let network = MemoryNetwork::new();
    let (room, _) = joined_then_offline(&owner, &member, &network).await;
    // Not invites, which keep no slot: every ticket carries one.
    for name in ["First", "Second"] {
        owner
            .app
            .scoped_rooms()
            .define_role(
                &owner.device,
                room,
                name,
                hub_core::room_permissions::RoomPermissions::INVITE,
                Default::default(),
                test_now_ms(),
            )
            .unwrap();
    }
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
    // Three such ends in a row are a likely member's, BUSY 500 without a cooldown; the fourth
    // without progress is refused, BUSY 5000 with the cooldown.
    for attempt in 0..=MAX_SOON_IN_A_ROW {
        let refused = attempt == MAX_SOON_IN_A_ROW;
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
        write(&mut send, push(vec![newest.clone()])).await.unwrap();
        let end = loop {
            match tokio::time::timeout(Duration::from_secs(2), read_past_heads(room, &mut recv))
                .await
            {
                Ok(RoomScopedFrameKind::WantOps { .. }) => {}
                Ok(other) => break other,
                Err(_) => drop(write(&mut send, voice(room)).await.unwrap()),
            }
        };
        let retry = if refused { 5_000 } else { 500 };
        assert!(
            matches!(
                end,
                RoomScopedFrameKind::Close {
                    code: RoomScopedCloseCode::BUSY,
                    retry_after_ms: Some(ms)
                } if ms == retry
            ),
            "{attempt}: {end:?}"
        );
        assert!(start.elapsed() >= DEADLINE - Duration::from_secs(1));
        let expected = if refused {
            Recovered::Refused("deadline")
        } else {
            Recovered::Proven("deadline")
        };
        assert_eq!(
            ended_with(&member, stranger.account_id()).last(),
            Some(&(expected, retry)),
            "{attempt}"
        );
        send.shutdown().await.unwrap();
        settle().await;
        assert_eq!(space_ops(&member, room), before);
        assert_eq!(
            cooling_down(&member, room, stranger.account_id()),
            refused,
            "{attempt}"
        );
    }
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
        if mode == "bytes" || mode == "no_first_heads" {
            // Only a foreign scope is advertised; the responder must never answer it.
            let other = RoomId::from_bytes([0x92; 32]);
            let ids = (1..=32)
                .map(|n| RoomOperationId::from_bytes([n; 32]))
                .collect::<Vec<_>>();
            let mut bytes = write(&mut send, heads(other, ids.clone())).await.unwrap();
            if mode == "bytes" {
                // Past the responder's byte bound (`MAX_BYTES`, the bytes it reads of what it
                // does not hold), whatever that bound is.
                while bytes <= MAX_BYTES {
                    match write(&mut send, heads(other, ids.clone())).await {
                        Ok(n) => bytes += n,
                        Err(_) => break,
                    }
                }
                assert!(
                    bytes > MAX_BYTES,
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
        let reason = match mode {
            "signature" => "unverified_operation",
            "bytes" => "byte_limit",
            _ => "no_first_heads",
        };
        assert_eq!(
            ended_with(&owner, stranger.account_id()),
            vec![(Recovered::Refused(reason), 5_000)],
            "{mode}"
        );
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

/// SF-1: a lasting local fault answers a pair BUSY 500 only for a few attempts in a row, then
/// BUSY 5000 with the cooldown; progress or membership starts the run afresh, and the run
/// expires with the cooldown's span.
#[tokio::test(start_paused = true)]
async fn soon_again_ends_are_refused_past_a_few_in_a_row() {
    let book = CatchUps::default();
    let room = RoomId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    for _ in 0..MAX_SOON_IN_A_ROW {
        assert_eq!(
            book.settle(room, peer, Recovered::Transient),
            Recovered::Transient
        );
    }
    assert_eq!(
        book.settle(room, peer, Recovered::Transient),
        Recovered::Refused("transient_run")
    );
    // The refusal ended the run.
    assert_eq!(
        book.settle(room, peer, Recovered::Transient),
        Recovered::Transient
    );
    assert_eq!(
        book.settle(room, peer, Recovered::Proven("deadline")),
        Recovered::Proven("deadline")
    );
    assert_eq!(
        book.settle(room, peer, Recovered::Progress),
        Recovered::Progress
    );
    assert!(
        book.0.lock().unwrap().rooms.is_empty(),
        "nothing is kept for a fresh run"
    );
    for _ in 0..MAX_SOON_IN_A_ROW {
        book.settle(room, peer, Recovered::Transient);
    }
    // A run older than the cooldown's span is gone at the next attempt.
    tokio::time::advance(COOLDOWN).await;
    drop(book.begin(RoomId::from_bytes([3; 32]), peer).unwrap());
    assert!(!book.0.lock().unwrap().rooms.contains_key(&room));
    assert_eq!(
        book.settle(room, peer, Recovered::Transient),
        Recovered::Transient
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

/// 0.0.1 test #63: a pair's BUSY refusal is logged once per change of its reason, not once per
/// attempt: a cooldown's refusal repeats the one that started it, and any other end forgets it.
#[test]
fn a_pair_refusal_is_noted_once_per_change_of_reason() {
    let book = CatchUps::default();
    let (room, peer) = (RoomId::from_bytes([1; 32]), AccountId::from_bytes([2; 32]));
    let note = |recovered| book.note_refusal(room, peer, recovered);
    assert_eq!(
        note(Recovered::Refused("holds_nothing")),
        Some("holds_nothing")
    );
    assert_eq!(note(Recovered::Refused("pair_cooldown")), None);
    assert_eq!(note(Recovered::Refused("holds_nothing")), None);
    assert_eq!(note(Recovered::Refused("deadline")), Some("deadline"));
    assert_eq!(note(Recovered::Progress), None);
    assert_eq!(note(Recovered::Refused("deadline")), Some("deadline"));
    let other = AccountId::from_bytes([3; 32]);
    assert_eq!(
        book.note_refusal(room, other, Recovered::Refused("deadline")),
        Some("deadline")
    );
}
