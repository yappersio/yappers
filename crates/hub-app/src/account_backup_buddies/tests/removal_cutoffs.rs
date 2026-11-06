//! A device removal keeps the friendships its removed device made: the friends get the
//! removal's lane cutoffs (`crate::relationship_freeze_evidence`), and admit them on the proof
//! alone even after the removal already stopped them holding this account as a friend.
use super::*;
use hub_core::{ids::RelationshipEventId, wire::ContactState};

fn accepted(app: &HubApp, peer: AccountId) -> bool {
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    app.current_account_view(local)
        .unwrap()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .any(|contact| contact.peer_account == peer && contact.state == ContactState::ACCEPTED)
}

/// Sends `delivery` from `sender` to `receiver` directly; `true` when it was receipted.
async fn deliver(
    sender: &HubApp,
    sender_server: &BuddyServer,
    receiver_server: &BuddyServer,
    delivery: &hub_store::OutboxDelivery,
) -> bool {
    let authority = sender
        .prepare_packet_authority(&delivery.envelope, sender_server.node.signing_device())
        .unwrap();
    let packet = hub_core::friend::FriendPacketBody {
        version: WireVersion::new(),
        authority: authority.carrier,
        packet: delivery.envelope.clone(),
        ext: Default::default(),
    };
    let Ok(receipt) = bounded(hub_net::FriendPacketClient::new().send(
        sender_server.node.endpoint(),
        receiver_server.node.endpoint().addr(),
        &packet,
        &authority.page_plan,
    ))
    .await
    else {
        return false;
    };
    sender
        .deliveries()
        .apply_receipt_exchange(&receipt, now_ms())
        .unwrap();
    true
}

/// `receiver` stores `sender`'s current governance of `account`, as a manifest refresh does.
fn learn_governance(receiver: &HubApp, local: AccountId, sender: &HubApp, account: AccountId) {
    let authority = sender.current_manifest_authority(account).unwrap();
    receiver
        .store()
        .peer_governance()
        .merge_verified_closure(local, account, authority.operations())
        .unwrap();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(authority.manifest(), authority.operations())
        .unwrap();
    receiver
        .store()
        .manifests()
        .put_trusted(
            &catalog
                .validated_manifest(authority.manifest().manifest_id)
                .unwrap(),
        )
        .unwrap();
    receiver.rebuild_account_view(local).unwrap();
}

/// A DM from `sender` to the account `receiver_server` runs; `true` when it was receipted.
async fn message(
    sender: &HubApp,
    sender_server: &BuddyServer,
    receiver_server: &BuddyServer,
) -> bool {
    let delivery = sender
        .friend_packet_authoring()
        .enqueue(
            sender_server.node.shared_signing_device(),
            sender
                .current_manifest_authority(sender_server.account())
                .unwrap(),
            receiver_server.account(),
            hub_core::wire::ContentType::new(hub_store::MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned())
                .unwrap(),
            b"still friends",
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    deliver(sender, sender_server, receiver_server, &delivery).await
}

/// The author asked one friend and accepted the other's request; its sibling removes it. The
/// friend that learned the removal first stops holding the account as a friend and refuses its
/// packets, admits the cutoffs on their proof all the same, and is a friend again; the friend
/// that learns the removal with the cutoffs stays one throughout. A forged or foreign opening
/// is refused and changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_device_keeps_the_friendships_it_made_at_the_friends() {
    let (author, _author_dir) = account();
    let (asked, _asked_dir) = account();
    let (asker, _asker_dir) = account();
    let author_server = bounded(BuddyServer::start(author.clone())).await;
    let asked_server = bounded(BuddyServer::start(asked.clone())).await;
    let asker_server = bounded(BuddyServer::start(asker.clone())).await;
    befriend(&author, &author_server, &asked, &asked_server).await;
    befriend(&asker, &asker_server, &author, &author_server).await;
    let local = author_server.account();
    let backup = author
        .export_account_state(Some(&root(&author)), preferences(), &mut OsEntropy)
        .unwrap();
    let identity = author.store().local_identity().unwrap().unwrap();
    let removed = (identity.device_id(), identity.device_generation());

    let (survivor, _survivor_dir) = fresh_sibling(&author);
    assert_eq!(
        survivor
            .adopt_account_backup(Some(&root(&survivor)), backup.bytes())
            .unwrap()
            .contacts,
        2
    );
    let survivor_server = bounded(BuddyServer::start(survivor.clone())).await;
    // Each friend learns the surviving device from its packets.
    assert!(message(&survivor, &survivor_server, &asked_server).await);
    assert!(message(&survivor, &survivor_server, &asker_server).await);

    let (reports, failure) = survivor.devices().revoke_many(root(&survivor), &[removed]);
    assert!(failure.is_none(), "{failure:?}");
    let removal = reports[0].governance_op_id;

    // The asked friend learns the removal before its cutoffs, as a manifest refresh brings it:
    // the acceptance of the removed device's request is frozen, and the friendship with it.
    learn_governance(&asked, asked_server.account(), &survivor, local);
    assert!(!accepted(&asked, local));
    assert!(!message(&survivor, &survivor_server, &asked_server).await);

    let evidence =
        crate::relationship_freeze_evidence::removal_evidence(&survivor, local, removal).unwrap();
    let (_, asked_evidence) = evidence
        .iter()
        .find(|(peer, _)| *peer == asked_server.account())
        .expect("the removal froze the asked friend's acceptance lane");
    let mut foreign = asked_evidence.clone();
    let mut openings = foreign.openings.as_slice().to_vec();
    openings[0].revoke_governance_op_id = hub_core::ids::GovernanceOpId::from_bytes([9; 32]);
    foreign.openings = hub_core::bounded::BoundedVec::new(openings).unwrap();
    assert!(
        asked
            .adopt_relationship_freeze_evidence(asked_server.account(), local, None, &foreign)
            .is_err()
    );
    let mut forged = asked_evidence.clone();
    let mut openings = forged.openings.as_slice().to_vec();
    openings[0].lane_head.event_id = RelationshipEventId::from_bytes([9; 32]);
    forged.openings = hub_core::bounded::BoundedVec::new(openings).unwrap();
    assert!(
        asked
            .adopt_relationship_freeze_evidence(asked_server.account(), local, None, &forged)
            .is_err()
    );
    assert!(
        !accepted(&asked, local),
        "a refused opening changes nothing"
    );

    let deliveries = crate::relationship_freeze_evidence::send_removal_cutoffs(
        &survivor,
        survivor_server.node.signing_device(),
        local,
        removal,
    );
    assert_eq!(deliveries.len(), evidence.len());
    for delivery in &deliveries {
        let receiver = if delivery.envelope.to_account == asked_server.account() {
            &asked_server
        } else {
            &asker_server
        };
        // A friend that no longer holds the account refuses the packet but admits its proof;
        // the outbox's retry is receipted.
        if !deliver(&survivor, &survivor_server, receiver, delivery).await {
            assert!(deliver(&survivor, &survivor_server, receiver, delivery).await);
        }
    }
    assert!(accepted(&asked, local));
    assert!(accepted(&asker, local));
    assert!(message(&survivor, &survivor_server, &asked_server).await);
    assert!(message(&survivor, &survivor_server, &asker_server).await);

    bounded(survivor_server.shutdown()).await;
    bounded(asker_server.shutdown()).await;
    bounded(asked_server.shutdown()).await;
    bounded(author_server.shutdown()).await;
}
