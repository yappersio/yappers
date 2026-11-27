//! Current connection labels must not inherit online-presence privacy/expiry.
use super::*;
use std::collections::BTreeSet;

async fn actual_peer(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room: RoomId,
) -> ManualPeer {
    let listener = network.listen(owner.identity.iroh_endpoint_id(), ROOM_SCOPED_SESSION_ALPN);
    let dialer = network.dialer(member.identity.iroh_endpoint_id());
    let remote =
        iroh::EndpointId::from_bytes(owner.identity.iroh_endpoint_id().as_bytes()).unwrap();
    let (dialed, accepted) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(remote), ROOM_SCOPED_SESSION_ALPN),
        listener.accept()
    );
    let link = dialed.unwrap();
    let owner_link = accepted.unwrap();
    let (initiated, established) = tokio::join!(
        scoped_session_initiate(&member.app, Arc::clone(&link), room, &member.device, 2_000),
        scoped_session_accept(&owner.app, Arc::clone(&owner_link), &owner.device, 2_000)
    );
    initiated.unwrap();
    let owner_session = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        owner_link,
        established.unwrap(),
        Arc::clone(&owner.device),
    );
    let (send, mut recv) = link.open_bi().await.unwrap();
    let (frames_tx, frames) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok(frame) =
            read_frame_generic(&mut recv, &[MessageType::RoomScoped], FRAME_BOUND).await
        {
            let Ok(frame) = decode_canonical_body::<RoomScopedFrame>(frame.body()) else {
                break;
            };
            if frames_tx.send(frame.kind).is_err() {
                break;
            }
        }
    });
    ManualPeer {
        _link: link,
        send,
        frames,
        owner_session,
    }
}

#[tokio::test(start_paused = true)]
async fn connected_identity_survives_presence_expiry_and_sharing_off_then_ends_with_session() {
    let owner = TestAccount::create("t51-owner").await;
    let member = TestAccount::create("t51-member").await;
    let room = space_with_members(&owner, &[&member], 1_000);
    let network = MemoryNetwork::new();
    let mut peer = actual_peer(&network, &member, &owner, room).await;
    let created = presence_now_ms() - 5;
    peer.start(presence_states(
        room,
        vec![signed_state(&member, room, 1, PresenceFlags::NONE, created)],
    ))
    .await;
    let wanted = BTreeSet::from([member.identity.iroh_endpoint_id()]);
    let identities = || {
        owner
            .app
            .scoped_rooms()
            .connected_peer_identities(&wanted)
            .unwrap()
    };
    let shown = identities();
    let identity = shown
        .identities
        .get(&member.identity.iroh_endpoint_id())
        .unwrap();
    assert_eq!(identity.account_id, member.account_id());
    assert_eq!(identity.device_id, member.device.device_id());
    assert_eq!(identity.device_generation, member.device.generation());
    tokio::time::sleep(Duration::from_millis(EXPIRY_MS + 10)).await;
    // Owner rule (batch 16, item 11): the live session keeps the member online past its state.
    assert!(
        presence_of(&owner, room, member.account_id()).online,
        "a live session shows its member online after the state expired"
    );
    assert_eq!(
        identities().identities.len(),
        1,
        "live sync identity survives advertised presence expiry"
    );
    owner
        .app
        .scoped_rooms()
        .set_presence_sharing(Some(presence_now_ms()))
        .unwrap();
    assert_eq!(
        identities().identities.len(),
        1,
        "local presence privacy never hides a held connection"
    );
    peer.stop().await;
    settle().await;
    assert!(identities().identities.is_empty());
    let offline = || !presence_of(&owner, room, member.account_id()).online;
    assert!(
        eventually(LIVE_BOUND, offline).await,
        "the member never went offline with its session"
    );
}

#[tokio::test(start_paused = true)]
async fn an_authenticated_scoped_session_tags_its_endpoint_as_a_space_member() {
    let owner = TestAccount::create("t51-purpose-owner").await;
    let member = TestAccount::create("t51-purpose-member").await;
    let room = space_with_members(&owner, &[&member], 1_000);
    let network = MemoryNetwork::new();
    let peer = actual_peer(&network, &member, &owner, room).await;
    let endpoint =
        iroh::EndpointId::from_bytes(member.identity.iroh_endpoint_id().as_bytes()).unwrap();
    let purpose = hub_net::endpoint_purpose(endpoint).expect("the session authenticated its peer");
    assert_eq!(purpose.kind, hub_net::ConnectionPurposeKind::SpaceMember);
    assert_eq!(purpose.room_id, Some(room));
    assert_eq!(purpose.account_id, Some(member.account_id()));
    assert_eq!(purpose.device_id, Some(member.device.device_id()));
    peer.stop().await;
}

#[tokio::test(start_paused = true)]
async fn two_spaces_sharing_an_endpoint_do_not_create_two_device_identities() {
    let owner = TestAccount::create("t51-two-owner").await;
    let member = TestAccount::create("t51-two-member").await;
    let first_room = space_with_members(&owner, &[&member], 1_000);
    let second_room = space_with_members(&owner, &[&member], 3_000);
    let network = MemoryNetwork::new();
    let mut first = actual_peer(&network, &member, &owner, first_room).await;
    first
        .start(presence_states(
            first_room,
            vec![signed_state(
                &member,
                first_room,
                1,
                PresenceFlags::NONE,
                presence_now_ms(),
            )],
        ))
        .await;
    let mut second = actual_peer(&network, &member, &owner, second_room).await;
    second
        .start(presence_states(
            second_room,
            vec![signed_state(
                &member,
                second_room,
                1,
                PresenceFlags::NONE,
                presence_now_ms(),
            )],
        ))
        .await;
    let wanted = BTreeSet::from([member.identity.iroh_endpoint_id()]);
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .connected_peer_identities(&wanted)
            .unwrap()
            .identities
            .len(),
        1
    );
    first.stop().await;
    settle().await;
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .connected_peer_identities(&wanted)
            .unwrap()
            .identities
            .len(),
        1
    );
    second.stop().await;
}
