//! 6e E1: join links as governance records -- a link's creation and
//! revocation, and the invites minted through it, judged by what each invite
//! had seen. Linked as a child of governance/tests.rs.
use hub_core::{
    room_join_link::{
        RoomJoinLinkCreatedAction, RoomJoinLinkCreatedExt, RoomJoinLinkRevokedAction,
    },
    room_scoped_control::RoomTargetInviteExt,
    wire::Ed25519PublicKey,
};

use super::*;

/// `author`'s join link with `expires_at_ms` and `max_uses`.
fn create_link(
    story: &mut Story<'_>,
    author: usize,
    expires_at_ms: Option<u64>,
    max_uses: Option<u16>,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = RoomJoinLinkCreatedAction {
        version: WireVersion::new(),
        link_key: Ed25519PublicKey::from_bytes(story.builder.nonce()),
        expires_at_ms,
        max_uses,
        requires_approval: false,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::join_link_created(&action).unwrap();
    story.space_record(author, &control, parents)
}

fn revoke_link(
    story: &mut Story<'_>,
    author: usize,
    link: RoomOperationId,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = RoomJoinLinkRevokedAction {
        version: WireVersion::new(),
        link_operation_id: link,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::join_link_revoked(&action).unwrap();
    story.space_record(author, &control, parents)
}

/// `author`'s invite of `target` minted through `link`.
fn link_invite(
    story: &mut Story<'_>,
    author: usize,
    target: AccountId,
    link: RoomOperationId,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: target,
        invite_nonce: story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
        ext: RoomTargetInviteExt {
            link: Some(link),
            ..RoomTargetInviteExt::default()
        },
    };
    let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
    story.space_record(author, &control, parents)
}

/// The server mirror role is critical field 3 of the link record. Until the
/// mirror feature defines the role, a join through such a link is refused; a
/// link without it still joins.
#[test]
fn a_mirror_role_link_refuses_joins_while_a_plain_link_still_joins() {
    let cast = cast();
    let mut story = Story::new(&cast, 607, member_bits());
    let genesis = story.genesis;
    story.tick();
    let action = RoomJoinLinkCreatedAction {
        version: WireVersion::new(),
        link_key: Ed25519PublicKey::from_bytes(story.builder.nonce()),
        expires_at_ms: None,
        max_uses: Some(3),
        requires_approval: true,
        ext: RoomJoinLinkCreatedExt {
            mirror_role: Some(RoomOperationId::from_bytes([0x44; 32])),
            ..RoomJoinLinkCreatedExt::default()
        },
    };
    let control = RoomScopedControlAction::join_link_created(&action).unwrap();
    let mirror_link = story.space_record(0, &control, vec![genesis]);
    let mirror_invite = link_invite(&mut story, 0, MEMBER, mirror_link, vec![mirror_link]);
    let plain_link = create_link(&mut story, 0, None, None, vec![genesis]);
    let plain_invite = link_invite(&mut story, 0, MEMBER, plain_link, vec![plain_link]);

    let evaluator = assert_order_independent(&story, 607);
    assert_eq!(
        verdict(&evaluator, mirror_link),
        GovernanceVerdict::Effective
    );
    assert_eq!(
        verdict(&evaluator, mirror_invite),
        no_effect(ScopedRejectReason::MirrorRoleUnsupported)
    );
    assert_eq!(
        verdict(&evaluator, plain_invite),
        GovernanceVerdict::Effective
    );
    let state = evaluator.state();
    assert_eq!(
        state
            .join_link(mirror_link)
            .expect("the link stands")
            .mirror_role,
        Some(RoomOperationId::from_bytes([0x44; 32]))
    );
    assert!(!state.join_link_admits(mirror_link, NOW_MS));
    assert!(state.join_link_admits(plain_link, NOW_MS));
}

/// A revocation takes a link's effect from every invite that had seen it
/// and from none that had not, whatever order the records arrive in; the
/// state counts the effective uses and shows the link revoked.
#[test]
fn link_expiry_and_revocation_converge_across_devices() {
    let cast = cast();
    let mut story = Story::new(&cast, 601, member_bits());
    let genesis = story.genesis;
    let link = create_link(&mut story, 0, None, None, vec![genesis]);
    let first = link_invite(&mut story, 0, MEMBER, link, vec![link]);
    let member = story.accept(2, first, vec![first]);
    let revocation = revoke_link(&mut story, 0, link, vec![member]);
    let after = link_invite(&mut story, 0, THIRD, link, vec![revocation]);
    // Signed by the other owner device, which had not seen the revocation.
    let concurrent = link_invite(&mut story, 1, THIRD, link, vec![member]);
    let evaluator = assert_order_independent(&story, 601);
    for effective in [link, first, member, revocation, concurrent] {
        assert_eq!(verdict(&evaluator, effective), GovernanceVerdict::Effective);
    }
    assert_eq!(
        verdict(&evaluator, after),
        no_effect(ScopedRejectReason::JoinLinkRevoked)
    );
    let state = evaluator.state();
    assert!(state.is_member(MEMBER));
    assert!(state.join_link_revoked(link));
    assert_eq!(state.join_link_uses(link), 2);
    assert!(!state.join_link_admits(link, NOW_MS));
    let created = state.join_link(link).expect("the link stands");
    assert_eq!(created.creator_account_id, OWNER);
    assert_eq!(created.max_uses, None);

    // An expiring link: an invite signed at or after its expiry has none.
    let mut story = Story::new(&cast, 602, member_bits());
    let genesis = story.genesis;
    let expires_at_ms = story.builder.clock() + 4;
    let link = create_link(&mut story, 0, Some(expires_at_ms), None, vec![genesis]);
    let early = link_invite(&mut story, 0, MEMBER, link, vec![link]);
    for _ in 0..4 {
        story.tick();
    }
    let late = link_invite(&mut story, 0, THIRD, link, vec![early]);
    let evaluator = assert_order_independent(&story, 602);
    assert_eq!(verdict(&evaluator, early), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, late),
        no_effect(ScopedRejectReason::JoinLinkExpired)
    );
    let state = evaluator.state();
    assert!(state.join_link_admits(link, expires_at_ms - 1));
    assert!(!state.join_link_admits(link, expires_at_ms));
}

/// A link with one use left admits one invite that had seen none; one that
/// had seen the first has none, and a concurrent one overshoots the limit
/// rather than demoting anyone.
#[test]
fn a_used_up_link_mints_no_effective_invite() {
    let cast = cast();
    let mut story = Story::new(&cast, 603, member_bits());
    let genesis = story.genesis;
    let link = create_link(&mut story, 0, None, Some(1), vec![genesis]);
    let first = link_invite(&mut story, 0, MEMBER, link, vec![link]);
    let second = link_invite(&mut story, 0, THIRD, link, vec![first]);
    let concurrent = link_invite(&mut story, 1, THIRD, link, vec![link]);
    let evaluator = assert_order_independent(&story, 603);
    assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, second),
        no_effect(ScopedRejectReason::JoinLinkUsedUp)
    );
    assert_eq!(
        verdict(&evaluator, concurrent),
        GovernanceVerdict::Effective
    );
    let state = evaluator.state();
    assert_eq!(state.join_link_uses(link), 2);
    assert!(!state.join_link_admits(link, NOW_MS));
}

/// Concurrent mints at the limit, from two devices that each saw one use
/// left, converge on the same verdicts in every order: both stand.
#[test]
fn concurrent_mints_at_the_use_limit_converge() {
    let cast = cast();
    let mut story = Story::new(&cast, 604, member_bits());
    let genesis = story.genesis;
    let link = create_link(&mut story, 0, None, Some(2), vec![genesis]);
    let first = link_invite(&mut story, 0, MEMBER, link, vec![link]);
    let left_a = link_invite(&mut story, 0, THIRD, link, vec![first]);
    let left_b = link_invite(&mut story, 1, THIRD, link, vec![first]);
    let over = link_invite(&mut story, 0, THIRD, link, vec![left_a, left_b]);
    let evaluator = assert_order_independent(&story, 604);
    for effective in [first, left_a, left_b] {
        assert_eq!(verdict(&evaluator, effective), GovernanceVerdict::Effective);
    }
    assert_eq!(
        verdict(&evaluator, over),
        no_effect(ScopedRejectReason::JoinLinkUsedUp)
    );
    assert_eq!(evaluator.state().join_link_uses(link), 3);
}

/// Only an `invite` holder creates a link; its creator, or another `invite`
/// holder, revokes it; an invite naming a link it had not seen, or a record
/// that is no link, has no link to admit through; and a link stops when its
/// creator loses `invite`.
#[test]
fn link_records_need_their_rights_and_the_link_in_their_past() {
    let cast = cast();
    let plain = RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE);
    let mut story = Story::new(&cast, 605, plain);
    let (member, third) = join_both(&mut story);
    let rejected = |reason| GovernanceVerdict::Reject(GovernanceRejectReason::Rule(reason));
    let denied = create_link(&mut story, 2, None, None, vec![member, third]);
    let link = create_link(&mut story, 0, None, None, vec![member, third]);
    let not_creator = revoke_link(&mut story, 4, link, vec![link]);
    // The invite names the link but its past does not hold it.
    let unseen = link_invite(&mut story, 1, THIRD, link, vec![third]);
    let not_a_link = link_invite(&mut story, 0, THIRD, member, vec![link]);
    let evaluator = assert_order_independent(&story, 605);
    assert_eq!(
        verdict(&evaluator, denied),
        rejected(ScopedRejectReason::InvitePermissionDenied)
    );
    assert_eq!(verdict(&evaluator, link), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, not_creator),
        rejected(ScopedRejectReason::InvitePermissionDenied)
    );
    assert_eq!(
        verdict(&evaluator, unseen),
        rejected(ScopedRejectReason::InvalidJoinLinkContext)
    );
    assert_eq!(
        verdict(&evaluator, not_a_link),
        rejected(ScopedRejectReason::InvalidJoinLinkContext)
    );

    // MEMBER may invite by the default mask, creates a link, then is kicked:
    // an invite through the link signed after the kick has no effect.
    let mut story = Story::new(&cast, 606, member_bits());
    let (member, third) = join_both(&mut story);
    let link = create_link(&mut story, 2, None, None, vec![member, third]);
    let before = link_invite(&mut story, 0, THIRD, link, vec![link]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![before],
    );
    let after = link_invite(&mut story, 0, THIRD, link, vec![kick]);
    let evaluator = assert_order_independent(&story, 606);
    assert_eq!(verdict(&evaluator, before), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, after),
        no_effect(ScopedRejectReason::JoinLinkCreatorLostRight)
    );

    // MEMBER invites through a role: once it is unassigned, MEMBER's link
    // admits nobody, yet MEMBER may still revoke its own link as a member.
    let mut story = Story::new(&cast, 607, plain);
    let (member, third) = join_both(&mut story);
    let role = story.define_role(0, RoomPermissions::INVITE, vec![member, third]);
    let assignment = story.assign(0, role, MEMBER, member, vec![role]);
    let link = create_link(&mut story, 2, None, None, vec![assignment]);
    let unassignment = story.unassign(0, assignment, vec![link]);
    let after = link_invite(&mut story, 1, THIRD, link, vec![unassignment]);
    let own_revocation = revoke_link(&mut story, 2, link, vec![unassignment]);
    let evaluator = assert_order_independent(&story, 607);
    assert_eq!(verdict(&evaluator, link), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, after),
        no_effect(ScopedRejectReason::JoinLinkCreatorLostRight)
    );
    assert_eq!(
        verdict(&evaluator, own_revocation),
        GovernanceVerdict::Effective
    );
    assert!(evaluator.state().join_link_revoked(link));
}
