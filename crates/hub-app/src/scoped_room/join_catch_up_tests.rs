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
use tokio::io::AsyncWriteExt;

#[tokio::test(start_paused = true)]
async fn returning_member_learns_the_newcomer_without_the_issuer_and_receives_its_message() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let owner = TestAccount::create("17d-owner").await;
        let first = TestAccount::create("17d-returning").await;
        let second = TestAccount::create("17d-newcomer").await;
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
        old.shutdown().await.unwrap(); // X is offline before N is admitted.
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
        let topic = hub_core::room_scoped_session::derive_room_scoped_gossip_topic(
            &authoring::space_scope(room),
        )
        .unwrap()
        .unwrap();
        *newcomer
            .app
            .scoped_room_runtime
            .first_control
            .lock()
            .unwrap() = Some(RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::VoiceStateRequest { topic },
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
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "a member must redial after BUSY 500, without a protocol/yield floor"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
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
    })
    .await
    .expect("bounded returning-member scenario");
}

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
async fn invalid_signatures_operation_and_byte_bounds_and_deadline_leave_no_records() {
    for mode in ["signature", "operations", "bytes", "deadline"] {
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
        let fake = RoomOperationId::from_bytes([0x91; 32]);
        let start = tokio::time::Instant::now();
        if mode == "bytes" || mode == "deadline" {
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
            let mut op = before[0].clone();
            if mode == "signature" {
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
                op = governance::sign(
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
            }
            let root = if mode == "signature" {
                op.unsigned.operation_id
            } else {
                fake
            };
            write(&mut send, heads(room, vec![root])).await.unwrap();
            assert!(matches!(
                read(&mut recv).await,
                RoomScopedFrameKind::WantOps { .. }
            ));
            let copies = if mode == "signature" {
                vec![1]
            } else {
                vec![32, 32, 32, 32, 32, 32, 32, 32, 1]
            };
            for n in copies {
                if write(
                    &mut send,
                    RoomScopedFrameKind::OpsPush {
                        ops: RoomScopedOpsList::new(vec![op.clone(); n]).unwrap(),
                        objects: RoomScopedObjectBatch::new(vec![]).unwrap(),
                        ext: Default::default(),
                    },
                )
                .await
                .is_err()
                {
                    break;
                }
            }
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
        if mode == "deadline" {
            assert!(start.elapsed() <= Duration::from_secs(11));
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
    let scoped = crate::scoped_room::ScopedRoomUseCases {
        app: Arc::clone(&owner.app),
        admission_peer_authority: Some(held),
    };
    let resolved = scoped.resolve_authority(room, peer.account_id()).unwrap();
    assert!(
        Arc::ptr_eq(&resolved, &known),
        "explicit peer authority must never replace existing local knowledge"
    );
}

#[tokio::test(start_paused = true)]
async fn catch_up_failures_are_bounded_per_room_and_success_has_no_cooldown() {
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
        success.succeeded = true;
    }
    assert_eq!(book.0.lock().unwrap().rooms[&room].failed.len(), 5);
    for n in 0..MAX_PAIRS_PER_ROOM - 5 {
        let mut id = [9; 32];
        id[..8].copy_from_slice(&(n as u64).to_le_bytes());
        drop(book.begin(room, AccountId::from_bytes(id)).unwrap());
    }
    assert!(matches!(
        book.begin(room, AccountId::from_bytes([6; 32])),
        Err("room_pair_cap")
    ));
    assert_eq!(
        book.0.lock().unwrap().rooms[&room].failed.len(),
        MAX_PAIRS_PER_ROOM
    );
    let mut other_success = book.begin(other, AccountId::from_bytes([6; 32])).unwrap();
    other_success.succeeded = true;
    drop(other_success);
    assert!(!book.0.lock().unwrap().rooms.contains_key(&other));
    tokio::time::advance(COOLDOWN - Duration::from_millis(1)).await;
    assert!(book.begin(room, AccountId::from_bytes([1; 32])).is_err());
    tokio::time::advance(Duration::from_millis(1)).await;
    let mut success = book.begin(room, AccountId::from_bytes([1; 32])).unwrap();
    success.succeeded = true;
    drop(success);
    assert!(book.0.lock().unwrap().rooms.is_empty());
}
