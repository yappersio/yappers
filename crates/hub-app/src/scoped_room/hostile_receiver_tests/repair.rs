use super::*;

#[test]
fn an_automatic_demotion_repairs_misuse_in_every_delivery_order() {
    let w = World::new();
    let bits = RoomPermissions::MANAGE_SPACE
        .union(RoomPermissions::MANAGE_CHANNELS)
        .union(RoomPermissions::DELETE_OTHERS_MESSAGES);
    let role = w.role(ACTOR, bits, 1800);
    let first = w.send(OWNER, "g1 observed deletion target", 2000);
    let second = w.send(OWNER, "g1 unseen deletion target", 2010);
    w.copy_to_all(OWNER);
    let actor = &w.accounts[ACTOR];
    let rooms = actor.app.scoped_rooms();
    let seen_space = rooms
        .rename_space(actor.device(), w.room, "Misused Space", 2500)
        .unwrap();
    let seen_channel = rooms
        .update_channel(
            actor.device(),
            w.room,
            w.channel,
            Some("Misused channel"),
            None,
            None,
            2510,
        )
        .unwrap();
    let seen_delete = rooms
        .delete_message(actor.device(), w.room, w.channel, first, 2520)
        .unwrap();
    w.copy_to_all(ACTOR);
    // This is permitted misuse, not merely attempted author-side refusal.
    for receiver in [OWNER, READER_A, READER_B] {
        let state = w.state(receiver);
        assert!(state.is_effective(seen_space));
        assert!(state.is_effective(seen_channel));
        assert_eq!(state.name().unwrap().as_str(), "Misused Space");
        assert_eq!(
            state.channel(w.channel).unwrap().name.as_str(),
            "Misused channel"
        );
        assert!(w.deleted(receiver, first));
        assert!(!w.has_text(receiver, "g1 observed deletion target"));
        assert!(w.has_text(receiver, "g1 unseen deletion target"));
    }
    // The Owner has NOT observed these three continuations when removing the role.
    let hidden_space = rooms
        .rename_space(actor.device(), w.room, "Unseen takeover", 2600)
        .unwrap();
    let hidden_channel = rooms
        .update_channel(
            actor.device(),
            w.room,
            w.channel,
            Some("Unseen channel"),
            None,
            None,
            2610,
        )
        .unwrap();
    let hidden_delete = rooms
        .delete_message(actor.device(), w.room, w.channel, second, 2620)
        .unwrap();
    let owner = &w.accounts[OWNER];
    let owner_rooms = owner.app.scoped_rooms();
    let losses = owner_rooms
        .unassign_role(owner.device(), w.room, role, actor.id(), 2700)
        .unwrap();
    assert!(!losses.is_empty());
    let seen_body = w.operation(ACTOR, seen_channel).unsigned.id_body;
    let cut_chain = hub_core::room_cut::CutChain {
        scope: seen_body.scope,
        account: seen_body.author_account_id,
        device: seen_body.author_device_id,
        generation: seen_body.author_device_generation,
    };
    let root = w.state(OWNER).automatic_cut_root(losses[0]).unwrap();
    let proof = owner
        .app
        .store()
        .room_cut_proof(root, cut_chain)
        .unwrap()
        .unwrap();
    assert!(
        proof.tip.is_some_and(|tip| tip.seq >= seen_body.author_seq),
        "observed governance absent from source cut: {proof:?}"
    );
    // The unassignment itself carries its observed frontier. No second
    // manager action is needed to cut the unobserved stale operations.
    owner_rooms
        .rename_space(owner.device(), w.room, "G1 repaired", 2710)
        .unwrap();
    owner_rooms
        .update_channel(
            owner.device(),
            w.room,
            w.channel,
            Some("general restored"),
            None,
            None,
            2720,
        )
        .unwrap();

    // A: repair/loss first, then previously unseen validly signed actions.
    w.copy(OWNER, READER_A);
    w.copy(ACTOR, READER_A);
    // B: unseen actions first really affect its projection, then the same repair.
    w.copy(ACTOR, READER_B);
    assert_eq!(
        w.state(READER_B).name().unwrap().as_str(),
        "Unseen takeover"
    );
    assert!(w.deleted(READER_B, second));
    w.copy(OWNER, READER_B);
    for receiver in READERS {
        let state = w.state(receiver);
        assert_eq!(state.name().unwrap().as_str(), "G1 repaired");
        assert_eq!(
            state.channel(w.channel).unwrap().name.as_str(),
            "general restored"
        );
        assert!(state.is_member(actor.id()));
        assert!(!state.member_roles(actor.id()).contains(&role));
        // R2-06: no bit of `bits` remains, not merely "not all of them".
        let held = state.permission_of(actor.id()).unwrap();
        assert_eq!(held.intersection(bits), RoomPermissions::NONE, "{held:?}");
        assert!(state.is_effective(seen_space) && state.is_effective(seen_channel));
        assert_eq!(
            state.ineffective_reason(hidden_space),
            Some(ScopedRejectReason::PermissionRevoked)
        );
        assert_eq!(
            state.ineffective_reason(hidden_channel),
            Some(ScopedRejectReason::PermissionRevoked)
        );
        assert!(
            w.deleted(receiver, first),
            "an Owner-observed valid delete cannot be undone by removing the moderator"
        );
        assert!(
            !w.deleted(receiver, second),
            "the loss cuts the delete that the Owner never observed"
        );
        assert!(!w.has_text(receiver, "g1 observed deletion target"));
        assert!(w.has_text(receiver, "g1 unseen deletion target"));
        assert!(
            authoring::find_scope_operation(
                w.accounts[receiver].app.store(),
                w.operation(ACTOR, seen_delete).unsigned.id_body.scope,
                seen_delete
            )
            .unwrap()
            .is_some()
        );
        assert!(
            authoring::find_scope_operation(
                w.accounts[receiver].app.store(),
                w.operation(ACTOR, hidden_delete).unsigned.id_body.scope,
                hidden_delete
            )
            .unwrap()
            .is_some(),
            "without-effect evidence remains stored"
        );
        let account = &w.accounts[receiver];
        let search = account
            .app
            .scoped_rooms()
            .search_messages(
                account.device(),
                w.room,
                w.channel,
                "deletion target",
                None,
                50,
            )
            .unwrap();
        assert_eq!(search.results.len(), 1);
        governance::reload(&account.app, w.room);
        assert_eq!(
            w.state(receiver).ineffective_reason(hidden_space),
            Some(ScopedRejectReason::PermissionRevoked),
            "durable reload retains the repair"
        );
        assert!(w.state(receiver).is_admin(w.accounts[ADMIN_A].id()));
        assert!(w.state(receiver).is_admin(w.accounts[ADMIN_B].id()));
    }
    assert_eq!(w.unread(READER_A), w.unread(READER_B));
    // Losing moderation authority does not kick a member or prevent ordinary traffic.
    w.copy(OWNER, ACTOR);
    w.send(ACTOR, "g1 ordinary traffic after repair", 2800);
    for receiver in READERS {
        w.copy(ACTOR, receiver);
        assert!(w.has_text(receiver, "g1 ordinary traffic after repair"));
        assert!(w.deleted(receiver, first));
        assert!(!w.deleted(receiver, second));
    }
}
