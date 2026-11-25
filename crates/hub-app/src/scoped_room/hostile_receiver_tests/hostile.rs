use super::*;

#[test]
fn a_members_signed_space_setting_has_no_effect_at_any_receiver() {
    let w = World::new();
    let owner = &w.accounts[OWNER];
    owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), w.room, "Owner setting", 2000)
        .unwrap();
    w.copy_to_all(OWNER);
    let raw = w.raw_governance(
        ACTOR,
        authoring::space_scope(w.room),
        rename("Hostile setting"),
        2100,
    );
    for receiver in READERS {
        w.rule_denied(
            receiver,
            &raw,
            ScopedRejectReason::SpaceUpdatePermissionDenied,
        );
        assert_eq!(w.state(receiver).name().unwrap().as_str(), "Owner setting");
    }
    // A legitimate setting still propagates after the hostile attempt.
    owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), w.room, "Owner still governs", 2200)
        .unwrap();
    for receiver in READERS {
        w.copy(OWNER, receiver);
        assert_eq!(
            w.state(receiver).name().unwrap().as_str(),
            "Owner still governs"
        );
    }
}

#[test]
fn another_authors_tombstone_cannot_delete_but_an_admins_can() {
    let w = World::new();
    let target = w.send(READER_A, "g1 protected message", 2000);
    w.copy_to_all(READER_A);
    w.send(ACTOR, "g1 legitimate member traffic", 2010);
    w.copy_to_all(ACTOR);
    let actor = &w.accounts[ACTOR];
    let target_identity = actor
        .app
        .scoped_rooms()
        .indexed_message(w.room, w.channel, target)
        .unwrap()
        .unwrap()
        .identity;
    let membership = w
        .state(ACTOR)
        .channel_lane_basis(w.channel, actor.id())
        .unwrap();
    let scope = authoring::writer_scope(w.room, w.channel, actor.id(), membership);
    let (author_seq, previous_operation_id, causal_parents) =
        authoring::next_step_after(actor.app.store(), scope, actor.id(), actor.device(), &[])
            .unwrap();
    let authority = actor
        .app
        .scoped_rooms()
        .local_account_authority(w.room)
        .unwrap();
    let raw = raw_sign(
        actor.device(),
        RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope,
            author_account_id: actor.id(),
            author_device_id: actor.device().device_id(),
            author_device_generation: actor.device().generation(),
            author_manifest_id: authority.current_manifest().manifest_id,
            author_seq,
            previous_operation_id,
            causal_parents,
            authority: authoring::writer_authority(w.room, w.channel, membership).unwrap(),
            created_at_ms: 2100,
            operation_kind: RoomOperationKind::MODERATION,
            operation_body: BoundedBytes::new(
                encode_canonical_body(&ChannelMessageTombstone {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    message: target_identity,
                    original_create_operation_id: target,
                })
                .unwrap(),
            )
            .unwrap(),
        },
    );
    for receiver in READERS {
        let unread = w.unread(receiver);
        let report = w.admit(ACTOR, receiver, vec![raw.clone()]);
        assert!(
            report.pending.is_empty() && report.rejected.is_empty(),
            "valid stored tombstone, not a malformed rejection: {report:?}"
        );
        assert!(report.admitted.contains(&raw.unsigned.operation_id));
        // R2-05: the record is stored with effect (`ContentStanding::Effective`); what refuses
        // the deletion is the projection's rule that only the author or a delete-others holder
        // removes a message (`IndexBatch::touch_effect`). Reading it the way the moderation log
        // does proves the tombstone is well formed -- it joins its exact target, so a wrong
        // identity or lane authority would read as nothing -- and that the rules, not a
        // malformed shape, gave it no effect.
        let mut reader = index::ModerationLogReader::new(&w.accounts[receiver].app, w.room);
        let mut budget = 512;
        let index::ModerationTombstoneRead::Read(Some(read)) =
            reader.tombstone(&raw, &mut budget).unwrap()
        else {
            panic!("a well-formed tombstone joins its target");
        };
        assert_eq!(read.target, target);
        assert_eq!(read.target_account, w.accounts[READER_A].id());
        assert_eq!(
            (read.status, read.reason),
            ("without_effect", Some("rules_without_effect"))
        );
        assert!(!w.deleted(receiver, target));
        assert!(w.has_text(receiver, "g1 protected message"));
        assert!(w.has_text(receiver, "g1 legitimate member traffic"));
        assert_eq!(w.unread(receiver), unread);
        let account = &w.accounts[receiver];
        assert_eq!(
            account
                .app
                .scoped_rooms()
                .search_messages(account.device(), w.room, w.channel, "protected", None, 50)
                .unwrap()
                .results
                .len(),
            1
        );
    }
    // The moderation log lists only deletions that took effect: a moderator reading it never
    // sees "ACTOR deleted READER_A's message" for this attempt.
    let report = w.admit(ACTOR, ADMIN_A, vec![raw.clone()]);
    assert!(
        report.admitted.contains(&raw.unsigned.operation_id),
        "{report:?}"
    );
    assert!(
        !moderation_log_rows(&w.accounts[ADMIN_A], w.room)
            .iter()
            .any(|row| row.operation_id == raw.unsigned.operation_id
                || row.target_operation_id == Some(target)),
        "an unauthorized tombstone is no moderation action"
    );
    let admin = &w.accounts[ADMIN_A];
    admin
        .app
        .scoped_rooms()
        .delete_message(admin.device(), w.room, w.channel, target, 2200)
        .unwrap();
    assert!(
        moderation_log_rows(&w.accounts[ADMIN_A], w.room)
            .iter()
            .any(|row| row.target_operation_id == Some(target) && row.status == "effective"),
        "the authorized deletion is listed"
    );
    for receiver in READERS {
        w.copy(ADMIN_A, receiver);
        assert!(w.deleted(receiver, target));
        assert!(!w.has_text(receiver, "g1 protected message"));
    }
}

#[test]
fn a_self_role_escalation_cannot_add_unheld_bits() {
    let w = World::new();
    w.role(ACTOR, RoomPermissions::MANAGE_ROLES, 1800);
    let owner = &w.accounts[OWNER];
    let rooms = owner.app.scoped_rooms();
    let safe = rooms
        .define_role(
            owner.device(),
            w.room,
            "Already held",
            RoomPermissions::VIEW_CHANNEL,
            ScopedRoleLook::default(),
            1900,
        )
        .unwrap();
    let stronger = rooms
        .define_role(
            owner.device(),
            w.room,
            "Not held",
            RoomPermissions::BAN,
            ScopedRoleLook::default(),
            1910,
        )
        .unwrap();
    w.copy_to_all(OWNER);
    let actor = &w.accounts[ACTOR];
    actor
        .app
        .scoped_rooms()
        .assign_role(actor.device(), w.room, safe, actor.id(), 2000)
        .unwrap();
    w.copy_to_all(ACTOR);
    let before = w.state(READER_A).permission_of(actor.id()).unwrap();
    assert!(!before.contains(RoomPermissions::BAN));
    let control = RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
        version: WireVersion::new(),
        role_id: stronger,
        subject_account_id: actor.id(),
        subject_membership_operation_id: w.state(ACTOR).membership(actor.id()).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let raw = w.raw_governance(ACTOR, authoring::space_scope(w.room), control, 2100);
    for receiver in READERS {
        w.rule_denied(receiver, &raw, ScopedRejectReason::RoleGrantExceedsAuthor);
        let state = w.state(receiver);
        assert_eq!(state.permission_of(actor.id()), Some(before));
        assert!(state.member_roles(actor.id()).contains(&safe));
        assert!(!state.member_roles(actor.id()).contains(&stronger));
    }
}

fn kick_control(w: &World, target: usize) -> RoomScopedControlAction {
    let account = &w.accounts[target];
    let tip = w
        .operations(ACTOR)
        .into_iter()
        .filter(|op| {
            op.unsigned.id_body.scope == authoring::space_scope(w.room)
                && op.unsigned.id_body.author_account_id == account.id()
        })
        .max_by_key(|op| op.unsigned.id_body.author_seq)
        .unwrap();
    RoomScopedControlAction::denial(&RoomScopedDenialAction {
        version: WireVersion::new(),
        kind: RoomScopedDenialKind::GRANT_REVOKED,
        subject_account_id: account.id(),
        grant_operation_id: Some(w.state(ACTOR).membership(account.id()).unwrap()),
        cutoffs: BoundedVec::new(vec![RoomScopedChainCutoff {
            writer_membership_operation_id: None,
            device_id: account.device().device_id(),
            device_generation: account.device().generation(),
            author_seq: tip.unsigned.id_body.author_seq,
            last_operation_id: tip.unsigned.operation_id,
        }])
        .unwrap(),
        ext: Default::default(),
    })
    .unwrap()
    // ADR 0066: every manager loss now signs its frontier. This fixture only
    // exercises the privileged-subject rule, so an unobserved root suffices.
    .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0xA5; 32]))
}
#[test]
fn a_kick_holder_cannot_kick_an_admin_even_with_valid_kick_authority() {
    let w = World::new();
    w.role(ACTOR, RoomPermissions::KICK, 1800);
    // Separate honest receiver: identical signing/header path CAN kick an ordinary target.
    let ordinary = w.raw_governance(
        ACTOR,
        authoring::space_scope(w.room),
        kick_control(&w, READER_A),
        2000,
    );
    let report = w.admit(ACTOR, ADMIN_B, vec![ordinary]);
    assert!(
        report.rejected.is_empty() && report.pending.is_empty(),
        "{report:?}"
    );
    assert!(!w.state(ADMIN_B).is_member(w.accounts[READER_A].id()));
    let protected = w.raw_governance(
        ACTOR,
        authoring::space_scope(w.room),
        kick_control(&w, ADMIN_A),
        2010,
    );
    for receiver in READERS {
        w.rule_denied(receiver, &protected, ScopedRejectReason::PrivilegedSubject);
        let state = w.state(receiver);
        assert!(state.is_member(w.accounts[ADMIN_A].id()));
        assert!(state.is_admin(w.accounts[ADMIN_A].id()));
    }
}

#[test]
fn a_backdated_message_cannot_cross_an_observed_kick_cutoff() {
    let w = World::new();
    let kept = w.send(ACTOR, "g1 observed before kick", 2000);
    w.copy_to_all(ACTOR);
    for receiver in READERS {
        assert!(
            w.has_text(receiver, "g1 observed before kick"),
            "not readable before demotion for {receiver}"
        );
    }
    let owner = &w.accounts[OWNER];
    let kick = owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), w.room, w.accounts[ACTOR].id(), 4000)
        .unwrap();
    let kept_body = w.operation(ACTOR, kept).unsigned.id_body;
    let chain = hub_core::room_cut::CutChain {
        scope: kept_body.scope,
        account: kept_body.author_account_id,
        device: kept_body.author_device_id,
        generation: kept_body.author_device_generation,
    };
    let root = w.state(OWNER).automatic_cut_root(kick).unwrap();
    let opening = owner
        .app
        .store()
        .room_cut_proof(root, chain)
        .unwrap()
        .unwrap();
    assert!(
        opening
            .tip
            .is_some_and(|tip| tip.seq >= kept_body.author_seq),
        "source did not commit observed prefix: {opening:?}"
    );
    for receiver in READERS {
        w.copy(OWNER, receiver);
        assert!(!w.state(receiver).is_member(w.accounts[ACTOR].id()));
        assert_eq!(
            w.accounts[receiver]
                .app
                .store()
                .room_cut_proof(root, chain)
                .unwrap(),
            Some(opening.clone()),
            "receiver {receiver} lacks opening"
        );
        assert!(
            w.has_text(receiver, "g1 observed before kick"),
            "receiver {receiver}: standing {:?}, page {:?}",
            super::super::index::current_standing(&w.accounts[receiver].app, w.room, kept),
            w.accounts[receiver].app.scoped_rooms().messages(
                w.accounts[receiver].device(),
                w.room,
                w.channel,
                ScopedMessagePageRequest {
                    before: None,
                    limit: 50
                }
            )
        );
    }
    assert!(
        w.state(ACTOR).is_member(w.accounts[ACTOR].id()),
        "the hostile partition retains stale authority"
    );
    let original = w.send(ACTOR, "g1 backdated hostile continuation", 4100);
    let mut body = w.operation(ACTOR, original).unsigned.id_body;
    assert_eq!(body.previous_operation_id, Some(kept));
    body.created_at_ms = 3500;
    let raw = raw_sign(w.accounts[ACTOR].device(), body);
    assert!(raw.unsigned.id_body.created_at_ms < 4000);
    // The EXACT raw envelope and encrypted object still decrypt on an
    // honest Admin that has not learned the kick. The negative receivers
    // therefore cannot pass just because backdating damaged the payload.
    assert!(w.state(ADMIN_B).is_member(w.accounts[ACTOR].id()));
    let positive = w.admit(ACTOR, ADMIN_B, vec![raw.clone()]);
    assert!(
        positive.rejected.is_empty() && positive.pending.is_empty(),
        "{positive:?}"
    );
    assert!(positive.admitted.contains(&raw.unsigned.operation_id));
    assert!(w.has_text(ADMIN_B, "g1 backdated hostile continuation"));
    for receiver in READERS {
        let unread = w.unread(receiver);
        let report = w.admit(ACTOR, receiver, vec![raw.clone()]);
        assert!(
            report.rejected.is_empty() && report.pending.is_empty(),
            "cryptographically valid, fully evidenced message: {report:?}"
        );
        assert!(report.admitted.contains(&raw.unsigned.operation_id));
        assert_eq!(
            index::current_standing(&w.accounts[receiver].app, w.room, raw.unsigned.operation_id)
                .unwrap(),
            Some(index::ContentStanding::NoEffect(
                ScopedRejectReason::AfterDenialCutoff
            ))
        );
        assert!(!w.has_text(receiver, "g1 backdated hostile continuation"));
        assert_eq!(
            w.accounts[receiver]
                .app
                .store()
                .room_cut_proof(root, chain)
                .unwrap(),
            Some(opening.clone()),
            "receiver {receiver} lacks opening"
        );
        assert!(
            w.has_text(receiver, "g1 observed before kick"),
            "receiver {receiver}: standing {:?}, page {:?}",
            super::super::index::current_standing(&w.accounts[receiver].app, w.room, kept),
            w.accounts[receiver].app.scoped_rooms().messages(
                w.accounts[receiver].device(),
                w.room,
                w.channel,
                ScopedMessagePageRequest {
                    before: None,
                    limit: 50
                }
            )
        );
        assert_eq!(w.unread(receiver), unread);
        let account = &w.accounts[receiver];
        assert!(
            account
                .app
                .scoped_rooms()
                .search_messages(account.device(), w.room, w.channel, "backdated", None, 50)
                .unwrap()
                .results
                .is_empty()
        );
    }
}

#[test]
fn a_fork_below_an_observed_cutoff_cannot_replace_the_kept_branch() {
    let w = World::new();
    w.role(ACTOR, RoomPermissions::MANAGE_SPACE, 1800);
    let scope = authoring::space_scope(w.room);
    let first = w.raw_governance(ACTOR, scope, rename("G1 fork first"), 2000);
    let report = w.admit(ACTOR, ACTOR, vec![first]);
    assert!(report.rejected.is_empty() && report.pending.is_empty());
    let hidden = w.raw_governance(ACTOR, scope, rename("G1 fork hidden"), 2100);
    let kept = w.raw_governance(ACTOR, scope, rename("G1 fork kept"), 2110);
    assert_eq!(
        hidden.unsigned.id_body.author_seq,
        kept.unsigned.id_body.author_seq
    );
    assert_eq!(
        hidden.unsigned.id_body.previous_operation_id,
        kept.unsigned.id_body.previous_operation_id
    );
    assert_ne!(hidden.unsigned.operation_id, kept.unsigned.operation_id);
    let kept_id = kept.unsigned.operation_id;
    let report = w.admit(ACTOR, ACTOR, vec![kept]);
    assert!(report.rejected.is_empty() && report.pending.is_empty());
    w.copy_to_all(ACTOR);
    let owner = &w.accounts[OWNER];
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), w.room, w.accounts[ACTOR].id(), 2200)
        .unwrap();
    for receiver in READERS {
        w.copy(OWNER, receiver);
        let report = w.admit(ACTOR, receiver, vec![hidden.clone()]);
        assert!(
            report.pending.is_empty() && report.rejected.is_empty(),
            "{report:?}"
        );
        assert!(report.admitted.contains(&hidden.unsigned.operation_id));
        let state = w.state(receiver);
        assert!(state.is_effective(kept_id));
        assert_eq!(
            state.ineffective_reason(hidden.unsigned.operation_id),
            Some(ScopedRejectReason::AfterDenialCutoff)
        );
        assert!(!state.is_member(w.accounts[ACTOR].id()));
    }
}

/// Every row of `account`'s moderation log of `room`, across continuations.
fn moderation_log_rows(account: &Account, room: RoomId) -> Vec<crate::ScopedModerationLogRow> {
    let mut cursor = None;
    let mut rows = Vec::new();
    for _ in 0..100 {
        let page = account
            .app
            .scoped_rooms()
            .moderation_log(room, cursor)
            .unwrap();
        rows.extend(page.rows);
        cursor = page.next_cursor;
        if cursor.is_none() {
            return rows;
        }
    }
    panic!("bounded moderation log cursor did not finish");
}
