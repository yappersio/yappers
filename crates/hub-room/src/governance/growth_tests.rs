//! Growth fixtures for the rules lane (the 24-governance-growth-audit,
//! G0/R1/R2): the marginal cost of one governance write at H, 2H and 4H
//! records of a subject's history. Ignored by default; run in release with
//! `-p hub-room --lib growth_tests -- --ignored`.
//!
//! Each measurement builds one signed history at the largest size through an
//! incremental evaluator (setup, untimed), then replays each prefix in a
//! fresh evaluator, warms the state tracker, and times the next record's
//! insert plus the state it changes. The cross-checks are off for these runs,
//! as the checkpoint measurements do.

use super::*;

use std::time::{Duration, Instant};

use hub_core::room_permissions::RoomPermissions;
use hub_core::room_scoped_control::{
    RoomChannelAccessGrantedAction, RoomChannelAccessRevokedAction, RoomRoleDefinedAction,
    RoomRoleUpdatedAction,
};

/// A cast of `members` accounts beside the owner, each with one device.
fn growth_cast(members: usize) -> Vec<Author> {
    let mut cast = vec![cast().remove(0)];
    for index in 1..=members {
        let mut account = [0x5c; 32];
        account[..8].copy_from_slice(&(index as u64).to_be_bytes());
        let mut manifest = [0x6d; 32];
        manifest[..8].copy_from_slice(&(index as u64).to_be_bytes());
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy((index % 251) as u8 + 1)).unwrap(),
            account: AccountId::from_bytes(account),
            manifest: ManifestId::from_bytes(manifest),
        });
    }
    cast
}

/// One timed step at each history size: the next record's insert and the
/// state it changes, in microseconds, with the doubling ratio.
fn report_scaling(name: &str, sizes: &[usize], timings: &[Duration]) {
    for (index, (size, timing)) in sizes.iter().zip(timings).enumerate() {
        let ratio = if index == 0 {
            1.0
        } else {
            timing.as_secs_f64() / timings[index - 1].as_secs_f64()
        };
        eprintln!(
            "GROWTH {name}: H={size} next={:?} ({:.1} us) ratio={ratio:.2}",
            timing,
            timing.as_secs_f64() * 1_000_000.0
        );
    }
}

/// Times the write at index `size` of `inputs`: a fresh evaluator holds the
/// first `size` records, its state is warmed, then the next record is
/// inserted and the state it changes is built.
fn time_next(inputs: &[GovernanceInput], size: usize) -> Duration {
    let mut evaluator = evaluate(&inputs[..size]);
    let _ = evaluator.current_state();
    let started = Instant::now();
    let report = evaluator.insert(vec![inputs[size].clone()]);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    let _ = evaluator.current_state();
    started.elapsed()
}

/// The inputs of `story`, for replaying its prefixes.
fn growth_inputs(story: &SignedPermissionStory<'_>) -> Vec<GovernanceInput> {
    story.inputs()
}

/// R1: one role's updates, with a fixed set of holders. Each update's
/// readers are the earlier updates and the holders' assignments; after the
/// fix each reader reads a memo, not every version pairwise.
#[test]
#[ignore = "opt-in growth measurement: role updates per subject"]
fn measure_role_updates_per_subject() {
    let _no_memo_cross_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let members = 8;
    let sizes = [50_usize, 100, 200];
    let updates = *sizes.last().expect("sizes") + 1;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7101, member_bits());
    for index in 1..=members {
        story.join(index);
    }
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("growth readers".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE),
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    for author in cast.iter().skip(1).take(members) {
        let account = author.account;
        let membership = story
            .evaluator
            .current_state()
            .membership(account)
            .expect("member joined");
        story.control(
            0,
            None,
            RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
                version: WireVersion::new(),
                role_id: role,
                subject_account_id: account,
                subject_membership_operation_id: membership,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    for round in 0..updates {
        let permissions = if round % 2 == 0 {
            RoomPermissions::VIEW_CHANNEL
        } else {
            RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE)
        };
        story.control(
            0,
            None,
            RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
                version: WireVersion::new(),
                role_id: role,
                name: RoomChannelName::new(format!("growth readers {round}")).unwrap(),
                permissions,
                color: None,
                badge: None,
                hoist: false,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let inputs = growth_inputs(&story);
    // The update records are the last `updates` inputs.
    let first_update = inputs.len() - updates - 1;
    let timings: Vec<Duration> = sizes
        .iter()
        .map(|size| time_next(&inputs, first_update + size))
        .collect();
    report_scaling("role updates per subject", &sizes, &timings);
}

/// R1: everyone-mask updates. Every Space record reads the Everyone subject,
/// so before the fix each update re-judges every earlier record over every
/// version.
#[test]
#[ignore = "opt-in growth measurement: everyone-mask updates"]
fn measure_everyone_mask_updates() {
    let _no_memo_cross_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let members = 40;
    let sizes = [50_usize, 100, 200];
    let updates = *sizes.last().expect("sizes") + 1;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7102, member_bits());
    for index in 1..=members {
        story.join(index);
    }
    let base = member_bits();
    for round in 0..updates {
        let mask = if round % 2 == 0 {
            base.union(RoomPermissions::ADD_REACTIONS)
        } else {
            base
        };
        story.everyone(mask);
    }
    let inputs = growth_inputs(&story);
    let first_update = inputs.len() - updates - 2;
    let timings: Vec<Duration> = sizes
        .iter()
        .map(|size| time_next(&inputs, first_update + size))
        .collect();
    report_scaling("everyone-mask updates", &sizes, &timings);
}

/// D1: member churn with access revocations. Each revocation reaches every
/// member the grant covered, so before the fix every revocation recomputes
/// every member's part.
#[test]
#[ignore = "opt-in growth measurement: member access revocations"]
fn measure_access_revocations() {
    let _no_memo_cross_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let members = 110;
    let sizes = [25_usize, 50, 100];
    let revocations = *sizes.last().expect("sizes") + 1;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7103, member_bits());
    for index in 1..=members {
        story.join(index);
    }
    let channel = story.channel();
    let mut grants = Vec::with_capacity(revocations);
    for author in cast.iter().skip(1).take(revocations) {
        let account = author.account;
        let membership = story
            .evaluator
            .current_state()
            .membership(account)
            .expect("member joined");
        grants.push(
            story.control(
                0,
                Some(channel),
                RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
                    version: WireVersion::new(),
                    grantee: RoomChannelAccessGrantee::Member {
                        account_id: account,
                        membership_operation_id: membership,
                    },
                    mode: RoomChannelAccessMode::READ_WRITE,
                    history: hub_core::room_permissions::RoomHistoryEntitlement::ALL_RETAINED,
                    ext: Default::default(),
                })
                .unwrap(),
            ),
        );
    }
    for grant in &grants {
        story.control(
            0,
            Some(channel),
            RoomScopedControlAction::channel_access_revoked(&RoomChannelAccessRevokedAction {
                version: WireVersion::new(),
                grant_operation_id: *grant,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let inputs = growth_inputs(&story);
    let first_revocation = inputs.len() - revocations - 1;
    let timings: Vec<Duration> = sizes
        .iter()
        .map(|size| time_next(&inputs, first_revocation + size))
        .collect();
    report_scaling("member access revocations", &sizes, &timings);
}

/// R2/D2: role edits with many holders. Each edit queues every holder's
/// account part; before the fix each part recomputes the role's reductions
/// pairwise and keeps one take per reduction.
#[test]
#[ignore = "opt-in growth measurement: role edits with many holders"]
fn measure_role_edits_with_many_holders() {
    let _no_memo_cross_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let members = 80;
    let sizes = [25_usize, 50, 100];
    let updates = *sizes.last().expect("sizes") + 1;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7104, member_bits());
    for index in 1..=members {
        story.join(index);
    }
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("growth holders".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL
                .union(RoomPermissions::SEND_MESSAGE)
                .union(RoomPermissions::ADD_REACTIONS),
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    for author in cast.iter().skip(1).take(members) {
        let account = author.account;
        let membership = story
            .evaluator
            .current_state()
            .membership(account)
            .expect("member joined");
        story.control(
            0,
            None,
            RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
                version: WireVersion::new(),
                role_id: role,
                subject_account_id: account,
                subject_membership_operation_id: membership,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    for round in 0..updates {
        let permissions = if round % 2 == 0 {
            RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE)
        } else {
            RoomPermissions::VIEW_CHANNEL
                .union(RoomPermissions::SEND_MESSAGE)
                .union(RoomPermissions::ADD_REACTIONS)
        };
        story.control(
            0,
            None,
            RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
                version: WireVersion::new(),
                role_id: role,
                name: RoomChannelName::new(format!("growth holders {round}")).unwrap(),
                permissions,
                color: None,
                badge: None,
                hoist: false,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let inputs = growth_inputs(&story);
    let first_update = inputs.len() - updates - 1;
    let timings: Vec<Duration> = sizes
        .iter()
        .map(|size| time_next(&inputs, first_update + size))
        .collect();
    report_scaling("role edits with many holders", &sizes, &timings);
}

/// R2 item 15: one channel's override versions. Every override reader folds
/// the subject's versions, so the next override's cost is what the per-subject
/// memo and its chain fast path must keep linear.
#[test]
#[ignore = "opt-in growth measurement: channel overrides"]
fn measure_channel_overrides() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let _no_memo_cross_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let members = 40;
    let sizes = [50_usize, 100, 200];
    let updates = *sizes.last().expect("sizes") + 1;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7106, member_bits());
    for index in 1..=members {
        story.join(index);
    }
    let channel = story.channel();
    for round in 0..updates {
        let allow = if round % 2 == 0 {
            RoomPermissions::ATTACH_FILES
        } else {
            RoomPermissions::NONE
        };
        story.override_(0, channel, Target::Everyone, allow, RoomPermissions::NONE);
    }
    let inputs = growth_inputs(&story);
    let first_update = inputs.len() - updates - 1;
    let timings: Vec<Duration> = sizes
        .iter()
        .map(|size| time_next(&inputs, first_update + size))
        .collect();
    report_scaling("channel overrides", &sizes, &timings);
}

/// R2: a role reduction and an access revocation keep one shared descriptor
/// each, take no per-member row, and still answer every holder's incarnation.
#[test]
fn shared_loss_descriptors_take_no_per_member_rows() {
    let members = 12;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7105, member_bits());
    let channel = story.channel();
    story.join(1);
    let first_membership = story
        .evaluator
        .current_state()
        .membership(cast[1].account)
        .expect("first member joined");
    let grant = story.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
            version: WireVersion::new(),
            grantee: RoomChannelAccessGrantee::Member {
                account_id: cast[1].account,
                membership_operation_id: first_membership,
            },
            mode: RoomChannelAccessMode::READ_WRITE,
            history: hub_core::room_permissions::RoomHistoryEntitlement::ALL_RETAINED,
            ext: Default::default(),
        })
        .unwrap(),
    );
    for index in 2..=members {
        story.join(index);
    }
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("descriptor holders".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL
                .union(RoomPermissions::SEND_MESSAGE)
                .union(RoomPermissions::ATTACH_FILES),
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let mut holders = Vec::new();
    for author in cast.iter().skip(1).take(10) {
        let membership = story
            .evaluator
            .current_state()
            .membership(author.account)
            .expect("member joined");
        story.control(
            0,
            None,
            RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
                version: WireVersion::new(),
                role_id: role,
                subject_account_id: author.account,
                subject_membership_operation_id: membership,
                ext: Default::default(),
            })
            .unwrap(),
        );
        holders.push((author.account, membership));
    }
    let before = story.evaluator.current_state();
    let (_, _, takes_before) = before.shared_loss_counts();
    let reduction = story.control(
        0,
        None,
        RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id: role,
            name: RoomChannelName::new("descriptor holders".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE),
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let revocation = story.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_access_revoked(&RoomChannelAccessRevokedAction {
            version: WireVersion::new(),
            grant_operation_id: grant,
            ext: Default::default(),
        })
        .unwrap(),
    );
    assert_eq!(
        story.evaluator.verdict(grant),
        Some(&GovernanceVerdict::Effective),
        "grant"
    );
    assert_eq!(
        story.evaluator.verdict(revocation),
        Some(&GovernanceVerdict::Effective),
        "revocation"
    );
    let state = story.evaluator.current_state();
    let (revocations, role_losses, takes_after) = state.shared_loss_counts();
    assert_eq!(revocations, 1, "one access-revocation descriptor");
    assert_eq!(role_losses, 1, "one role-reduction descriptor");
    assert_eq!(
        takes_after, takes_before,
        "neither loss adds a per-member take"
    );
    for (account, membership) in &holders {
        assert!(
            state.loss_subjects(reduction).contains(account),
            "the role reduction reaches {account:?}"
        );
        assert!(
            state
                .loss_incarnations(reduction, *account)
                .contains(membership),
            "the role reduction takes {membership:?}"
        );
    }
    assert_eq!(
        state.loss_incarnations(revocation, holders[0].0),
        BTreeSet::from([holders[0].1]),
        "the revocation takes the member's current incarnation"
    );
    assert!(
        !state
            .channel_permissions(holders[0].0, channel)
            .expect("member")
            .contains(RoomPermissions::ATTACH_FILES),
        "the reduction still takes the dropped bit"
    );
}
