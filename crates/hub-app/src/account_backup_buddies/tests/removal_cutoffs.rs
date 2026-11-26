//! A device removal keeps the friendships its removed device made: the friends get the
//! removal's lane cutoffs (`crate::relationship_freeze_evidence`), and admit them on the proof
//! alone even after the removal already stopped them holding this account as a friend.
use super::*;
use hub_core::{ids::RelationshipEventId, wire::ContactState};

fn accepted(app: &HubApp, peer: AccountId) -> bool {
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    app.current_checkpoint(local)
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
            hub_core::wire::ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "still friends",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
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

    // Both friendships rest on the device about to go: the asked friend's acceptance of its
    // request, and its acceptance of the asker's.
    let mut resting = survivor
        .friends_resting_on_devices(local, &[removed])
        .unwrap();
    resting.sort();
    let mut friends = vec![asked_server.account(), asker_server.account()];
    friends.sort();
    assert_eq!(resting, friends);

    let (reports, failure) = survivor.devices().revoke_many(root(&survivor), &[removed]);
    assert!(failure.is_none(), "{failure:?}");
    let removal = reports[0].governance_op_id;

    // The asked friend learns the removal before its cutoffs, as a manifest refresh brings it:
    // the acceptance of the removed device's request is frozen, and the friendship with it.
    learn_governance(&asked, asked_server.account(), &survivor, local);
    assert!(!accepted(&asked, local));
    assert!(!message(&survivor, &survivor_server, &asked_server).await);

    let asked_evidence = crate::relationship_freeze_evidence::peer_evidence(
        &survivor,
        local,
        asked_server.account(),
        removal,
    )
    .unwrap();
    let asked_evidence = asked_evidence
        .first()
        .expect("the removal froze the asked friend's acceptance lane");
    let tampered =
        |tamper: &dyn Fn(&mut hub_core::relationship_smt::RelationshipLaneFreezeOpening)| {
            let mut evidence = asked_evidence.clone();
            let mut lanes = evidence.lanes.as_slice().to_vec();
            let mut openings = lanes[0].openings.as_slice().to_vec();
            tamper(&mut openings[0]);
            lanes[0].openings = hub_core::bounded::BoundedVec::new(openings).unwrap();
            evidence.lanes = hub_core::bounded::BoundedVec::new(lanes).unwrap();
            evidence
        };
    let foreign = tampered(&|opening| {
        opening.revoke_governance_op_id = hub_core::ids::GovernanceOpId::from_bytes([9; 32]);
    });
    let forged = tampered(&|opening| {
        opening.lane_head.event_id = RelationshipEventId::from_bytes([9; 32]);
    });
    let before = asked.store().persisted_rows_fingerprint().unwrap();
    for evidence in [&foreign, &forged] {
        assert!(
            asked
                .adopt_relationship_freeze_evidence(asked_server.account(), local, None, evidence)
                .is_err()
        );
    }
    assert_eq!(asked.store().persisted_rows_fingerprint().unwrap(), before);
    assert!(
        !accepted(&asked, local),
        "a refused opening changes nothing"
    );

    let deliveries = crate::relationship_freeze_evidence::send_removal_cutoffs(
        &survivor,
        survivor_server.node.signing_device(),
        local,
        removal,
        &friends,
        &tokio_util::sync::CancellationToken::new(),
    );
    assert_eq!(deliveries.len(), 2, "one bundled packet per friend");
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

/// H-B: a friend that learns a device removal before it holds the lane cutoffs stops holding
/// this account as an accepted contact. The copy it holds for this account survives that
/// window: a held copy goes only on an explicit ending, never because the view lost the
/// friendship for a while.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_frozen_friendship_keeps_the_backup_copy_it_holds() {
    let (author, _author_dir) = account();
    let (friend, _friend_dir) = account();
    let author_server = bounded(BuddyServer::start(author.clone())).await;
    let friend_server = bounded(BuddyServer::start(friend.clone())).await;
    befriend(&author, &author_server, &friend, &friend_server).await;
    let local = author_server.account();
    let author_root = root(&author);
    let friend_root = root(&friend);
    author
        .set_backup_buddy(Some(&author_root), friend_server.account(), true)
        .unwrap();
    friend
        .set_backup_buddy(Some(&friend_root), local, true)
        .unwrap();
    let backup = author
        .export_account_state(Some(&author_root), preferences(), &mut OsEntropy)
        .unwrap();
    author
        .keep_own_backup_for_buddies(backup.bytes(), now_ms())
        .unwrap();
    assert_eq!(
        bounded(protocol::meet(
            &author,
            author_server.node.endpoint(),
            friend_server.account(),
            now_ms(),
        ))
        .await
        .unwrap(),
        protocol::MeetOutcome::Verified
    );
    assert!(
        friend
            .store()
            .backup_buddies()
            .held(local)
            .unwrap()
            .is_some(),
        "the friend holds this account's copy before the removal"
    );

    let identity = author.store().local_identity().unwrap().unwrap();
    let removed = (identity.device_id(), identity.device_generation());
    let (survivor, _survivor_dir) = fresh_sibling(&author);
    assert_eq!(
        survivor
            .adopt_account_backup(Some(&root(&survivor)), backup.bytes())
            .unwrap()
            .contacts,
        1
    );
    let survivor_server = bounded(BuddyServer::start(survivor.clone())).await;
    assert!(message(&survivor, &survivor_server, &friend_server).await);
    let (reports, failure) = survivor.devices().revoke_many(root(&survivor), &[removed]);
    assert!(failure.is_none(), "{failure:?}");
    let removal = reports[0].governance_op_id;

    // The friend learns the removal before the cutoffs, as a manifest refresh brings it: the
    // friendship is frozen and this account is no longer an accepted contact.
    learn_governance(&friend, friend_server.account(), &survivor, local);
    assert!(!accepted(&friend, local));
    let held = friend.store().backup_buddies().held(local).unwrap();
    assert!(held.is_some());

    let mut schedule = std::collections::BTreeMap::new();
    assert!(
        crate::account_backup_buddies::runtime::meet_due_for_test(
            &friend,
            friend_server.node.endpoint(),
            friend_server.account(),
            &mut schedule,
        )
        .await
    );
    assert_eq!(
        friend.store().backup_buddies().held(local).unwrap(),
        held,
        "a friendship frozen by a device removal is not an ending: the held copy stays"
    );

    // The cutoffs end the freeze: the friend is a contact again and still holds the copy.
    let deliveries = crate::relationship_freeze_evidence::send_removal_cutoffs(
        &survivor,
        survivor_server.node.signing_device(),
        local,
        removal,
        &[friend_server.account()],
        &tokio_util::sync::CancellationToken::new(),
    );
    assert_eq!(deliveries.len(), 1);
    for delivery in &deliveries {
        if !deliver(&survivor, &survivor_server, &friend_server, delivery).await {
            assert!(deliver(&survivor, &survivor_server, &friend_server, delivery).await);
        }
    }
    assert!(accepted(&friend, local));
    assert_eq!(
        friend.store().backup_buddies().held(local).unwrap(),
        held,
        "the copy stayed through the freeze"
    );

    bounded(friend_server.shutdown()).await;
    bounded(survivor_server.shutdown()).await;
    bounded(author_server.shutdown()).await;
}

/// RS-6: an explicit ending still drops the copy this device holds for the former friend.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_explicit_ending_still_drops_the_held_copy() {
    let (owner, _owner_dir) = account();
    let (holder, _holder_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let holder_server = bounded(BuddyServer::start(holder.clone())).await;
    befriend(&owner, &owner_server, &holder, &holder_server).await;
    let owner_account = owner_server.account();
    let owner_root = root(&owner);
    let holder_root = root(&holder);
    owner
        .set_backup_buddy(Some(&owner_root), holder_server.account(), true)
        .unwrap();
    holder
        .set_backup_buddy(Some(&holder_root), owner_account, true)
        .unwrap();
    let backup = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    owner
        .keep_own_backup_for_buddies(backup.bytes(), now_ms())
        .unwrap();
    assert_eq!(
        bounded(protocol::meet(
            &owner,
            owner_server.node.endpoint(),
            holder_server.account(),
            now_ms(),
        ))
        .await
        .unwrap(),
        protocol::MeetOutcome::Verified
    );
    assert!(
        holder
            .store()
            .backup_buddies()
            .held(owner_account)
            .unwrap()
            .is_some()
    );

    holder
        .friend_private_decisions()
        .block_ending_friendship(holder_server.node.signing_device(), owner_account, now_ms())
        .unwrap();
    let mut schedule = std::collections::BTreeMap::new();
    assert!(
        crate::account_backup_buddies::runtime::meet_due_for_test(
            &holder,
            holder_server.node.endpoint(),
            holder_server.account(),
            &mut schedule,
        )
        .await
    );
    assert_eq!(
        holder.store().backup_buddies().held(owner_account).unwrap(),
        None,
        "a blocked former friend's copy goes"
    );

    bounded(holder_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// RS-6: a signed removal that has not retired the pair still ends the friendship, so the copy
/// this device holds for the former friend goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_signed_removal_still_drops_the_held_copy() {
    let (owner, _owner_dir) = account();
    let (holder, _holder_dir) = account();
    let owner_server = bounded(BuddyServer::start(owner.clone())).await;
    let holder_server = bounded(BuddyServer::start(holder.clone())).await;
    befriend(&owner, &owner_server, &holder, &holder_server).await;
    let owner_account = owner_server.account();
    let owner_root = root(&owner);
    let holder_root = root(&holder);
    owner
        .set_backup_buddy(Some(&owner_root), holder_server.account(), true)
        .unwrap();
    holder
        .set_backup_buddy(Some(&holder_root), owner_account, true)
        .unwrap();
    let backup = owner
        .export_account_state(Some(&owner_root), preferences(), &mut OsEntropy)
        .unwrap();
    owner
        .keep_own_backup_for_buddies(backup.bytes(), now_ms())
        .unwrap();
    assert_eq!(
        bounded(protocol::meet(
            &owner,
            owner_server.node.endpoint(),
            holder_server.account(),
            now_ms(),
        ))
        .await
        .unwrap(),
        protocol::MeetOutcome::Verified
    );
    assert!(
        holder
            .store()
            .backup_buddies()
            .held(owner_account)
            .unwrap()
            .is_some()
    );

    // An ordinary removal on the holder's own lane, without a block or a retirement.
    holder
        .friend_authoring()
        .end_friendship(
            holder_server.node.signing_device(),
            holder
                .current_manifest_authority(holder_server.account())
                .unwrap(),
            holder
                .prepared_local_hub_card(now_ms())
                .unwrap()
                .unwrap()
                .card(),
            owner_account,
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    assert!(
        holder
            .store()
            .relationships()
            .retired_peers(holder_server.account())
            .unwrap()
            .is_empty(),
        "the pair is not retired, so only the signed removal can end it"
    );
    let mut schedule = std::collections::BTreeMap::new();
    assert!(
        crate::account_backup_buddies::runtime::meet_due_for_test(
            &holder,
            holder_server.node.endpoint(),
            holder_server.account(),
            &mut schedule,
        )
        .await
    );
    assert_eq!(
        holder.store().backup_buddies().held(owner_account).unwrap(),
        None,
        "a signed removal ends the friendship and drops the copy"
    );

    bounded(holder_server.shutdown()).await;
    bounded(owner_server.shutdown()).await;
}

/// Sends `owner`'s friend request to `friend`, admitted there and left pending.
async fn request_only(
    owner: &HubApp,
    owner_server: &BuddyServer,
    friend: &HubApp,
    friend_server: &BuddyServer,
) {
    crate::friend_test_support::know_peer(owner, friend);
    crate::friend_test_support::know_peer(friend, owner);
    let card = friend
        .prepared_local_hub_card(now_ms())
        .unwrap()
        .unwrap()
        .card()
        .clone();
    let now = now_ms();
    let request = owner
        .friend_authoring()
        .request(
            owner_server.node.shared_signing_device(),
            owner
                .current_manifest_authority(owner_server.account())
                .unwrap(),
            owner.prepared_local_hub_card(now).unwrap().unwrap().card(),
            &card,
            hub_core::friend::FriendDisplayName::new("Stranger".to_owned()).unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    bounded(hub_net::FriendRequestClient::new().send_request(
        owner_server.node.endpoint(),
        friend_server.node.endpoint().addr(),
        &request.request,
    ))
    .await
    .unwrap();
    crate::friend_test_support::admit_request(
        friend,
        friend_server.node.signing_device(),
        &request.request,
        owner
            .current_manifest_authority(owner_server.account())
            .unwrap()
            .operations(),
        now + 1,
    )
    .unwrap();
}

/// Removal cutoffs are admitted on their proof alone only from an account the pair still holds
/// a standing friendship with: a removed contact, a blocked friend, a pending stranger and an
/// unknown account get nothing decided, read beyond the pair document, or written.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cutoffs_on_proof_need_a_standing_friendship() {
    let (local, _local_dir) = account();
    let (removed, _removed_dir) = account();
    let (blocked, _blocked_dir) = account();
    let (stranger, _stranger_dir) = account();
    let (unknown, _unknown_dir) = account();
    let local_server = bounded(BuddyServer::start(local.clone())).await;
    let removed_server = bounded(BuddyServer::start(removed.clone())).await;
    let blocked_server = bounded(BuddyServer::start(blocked.clone())).await;
    let stranger_server = bounded(BuddyServer::start(stranger.clone())).await;
    befriend(&local, &local_server, &removed, &removed_server).await;
    befriend(&local, &local_server, &blocked, &blocked_server).await;
    request_only(&stranger, &stranger_server, &local, &local_server).await;
    let account_id = local_server.account();
    let device = local_server.node.signing_device();
    let now = now_ms();
    let card = local.prepared_local_hub_card(now).unwrap().unwrap();
    local
        .friend_authoring()
        .end_friendship(
            device,
            local.current_manifest_authority(account_id).unwrap(),
            card.card(),
            removed_server.account(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    local
        .friend_private_decisions()
        .block(device, blocked_server.account(), now)
        .unwrap();
    let unknown_account = unknown
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();

    let before = local.store().persisted_rows_fingerprint().unwrap();
    for peer in [
        removed_server.account(),
        blocked_server.account(),
        stranger_server.account(),
        unknown_account,
    ] {
        assert!(
            !local.freeze_evidence_bypass_allowed(account_id, peer),
            "no standing friendship with {peer:?}"
        );
    }
    assert_eq!(local.store().persisted_rows_fingerprint().unwrap(), before);

    bounded(stranger_server.shutdown()).await;
    bounded(blocked_server.shutdown()).await;
    bounded(removed_server.shutdown()).await;
    bounded(local_server.shutdown()).await;
}
