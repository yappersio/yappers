//! AS-7 row 2, OR-8 (`docs/design/protocol-guarantees.md`): equivocation sent to
//! different peers. One device signs two operations at one lane position and each
//! honest peer first receives only one of them. After the peers merge, both show
//! the same verdicts: in the forked range neither branch keeps effect (ADR 0066;
//! above it the chain heals, never-brick SP-6), and the retained hostile rows
//! stay within their cap.

use super::*;
use hub_core::{ids::RoomScopeId, room_scope::derive_room_scope_id};
use std::collections::BTreeMap;

/// The standings `holder` stores for `operations`, in order.
fn standings(holder: &TestAccount, operations: &[RoomOperationId]) -> Vec<ContentStanding> {
    operations
        .iter()
        .map(|operation_id| standing(holder, *operation_id))
        .collect()
}

#[test]
fn equivocation_sent_to_different_peers_merges_to_the_same_verdicts() {
    let owner = TestAccount::create("as7-or8-owner");
    let member = TestAccount::create("as7-or8-member");
    let third = TestAccount::create("as7-or8-third");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&third]);
    let message = send(&member, room_id, channel_id, "on one branch", 1_200);
    let genuine = lane_operations_of(&member, room_id, channel_id, member.account_id());
    let opened = genuine
        .iter()
        .find(|operation| {
            operation.unsigned.id_body.operation_kind == RoomOperationKind::WRITER_LANE_CONTROL
        })
        .expect("the member's OPENED")
        .unsigned
        .operation_id;
    let incarnation = membership(&member, room_id, member.account_id());
    let fork = forked_opened(&member, room_id, channel_id, incarnation);
    let fork_id = fork.unsigned.operation_id;

    // The owner receives one branch, the third peer the other.
    import(&member, &owner, room_id, genuine.clone());
    import_governance(&owner, &third, room_id, channel_id);
    import(&member, &third, room_id, vec![fork.clone()]);
    assert_eq!(standing(&owner, opened), ContentStanding::Effective);
    assert_eq!(
        standing(&owner, message.create_operation_id),
        ContentStanding::Effective
    );
    assert_eq!(standing(&third, fork_id), ContentStanding::Effective);

    // They merge: each now holds both branches.
    let report = import(&member, &owner, room_id, vec![fork]);
    assert!(report.admitted.contains(&fork_id), "{report:?}");
    import(&member, &third, room_id, genuine);
    let all = [opened, fork_id, message.create_operation_id];
    let equivocation = ContentStanding::NoEffect(ScopedRejectReason::Equivocation);
    // Never-brick SP-6: the forked position keeps no effect on either peer;
    // the message above it is linear again, but its anchor (the OPENED) lies
    // in the forked range, so it stands unanchored on both.
    let merged = vec![
        equivocation,
        equivocation,
        ContentStanding::NoEffect(ScopedRejectReason::Unanchored),
    ];
    assert_eq!(standings(&owner, &all), merged);
    assert_eq!(standings(&third, &all), standings(&owner, &all));
    assert_index_rebuilds(&owner, room_id, "owner after the merge");
    assert_index_rebuilds(&third, room_id, "third after the merge");

    // ADR 0066: a later loss names no tip and keeps no branch; both peers
    // keep the forked lane without effect alike.
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 2_000)
        .expect("the owner kicks the member");
    import_governance(&owner, &third, room_id, channel_id);
    assert_eq!(standings(&owner, &all), merged);
    assert_eq!(standings(&third, &all), standings(&owner, &all));
    assert_index_rebuilds(&owner, room_id, "owner after the kick");
    assert_index_rebuilds(&third, room_id, "third after the kick");
}

#[test]
fn equivocations_split_across_peers_stay_within_the_hostile_cap_after_the_merge() {
    let owner = TestAccount::create("as7-or8-cap-owner");
    let member = TestAccount::create("as7-or8-cap-member");
    let third = TestAccount::create("as7-or8-cap-third");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&third]);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1_100)
        .expect("open the member's lane");
    import_governance(&owner, &third, room_id, channel_id);
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    import_lanes_of(&member, &third, room_id, channel_id, member.account_id());
    let incarnation = membership(&member, room_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation);

    // 300 alternatives to the genuine OPENED, half signed to each peer.
    let forks: Vec<SignedRoomScopedOperation> = (0..300u32)
        .map(|index| {
            let mut nonce = [0x5a; 32];
            nonce[..4].copy_from_slice(&index.to_le_bytes());
            forged_opened_by(
                &member,
                member.device(),
                room_id,
                channel_id,
                incarnation,
                1,
                None,
                nonce,
                Vec::new(),
            )
        })
        .collect();
    let (to_owner, to_third): (Vec<_>, Vec<_>) = forks
        .iter()
        .cloned()
        .enumerate()
        .partition(|(index, _)| index.is_multiple_of(2));
    let admit = |holder: &TestAccount, operations: Vec<SignedRoomScopedOperation>| {
        for operation in operations {
            let operation_id = operation.unsigned.operation_id;
            let report = holder
                .app
                .scoped_rooms()
                .admit_batch(room_id, vec![operation], Vec::new())
                .expect("admit one fork");
            assert!(
                report.admitted.contains(&operation_id)
                    || report.rejected.iter().any(|rejection| {
                        rejection.operation_id == operation_id
                            && rejection.reason == ScopedAdmissionRejectReason::HostileChainCapacity
                    }),
                "a fork is either retained or refused for capacity: {report:?}"
            );
        }
    };
    admit(&owner, to_owner.iter().map(|(_, op)| op.clone()).collect());
    admit(&third, to_third.iter().map(|(_, op)| op.clone()).collect());
    // The merge: each peer is offered the other's half.
    admit(&owner, to_third.into_iter().map(|(_, op)| op).collect());
    admit(&third, to_owner.into_iter().map(|(_, op)| op).collect());

    let equivocation = ContentStanding::NoEffect(ScopedRejectReason::Equivocation);
    let mut retained = Vec::new();
    for holder in [&owner, &third] {
        let stored: BTreeSet<RoomOperationId> =
            authoring::fetch_scope_operations(holder.app.store(), scope)
                .expect("read the member's lane")
                .iter()
                .filter(|operation| {
                    operation.unsigned.id_body.author_device_id == member.device().device_id()
                })
                .map(|operation| operation.unsigned.operation_id)
                .collect();
        assert!(
            stored.len() <= 256,
            "the retained hostile rows stay within the cap: {}",
            stored.len()
        );
        for operation_id in &stored {
            assert_eq!(standing(holder, *operation_id), equivocation);
        }
        retained.push(stored);
    }
    // Whatever both peers retained, they judge alike (no effect on either).
    let shared: Vec<RoomOperationId> = retained[0].intersection(&retained[1]).copied().collect();
    assert!(!shared.is_empty(), "the genuine OPENED is held by both");
    assert_eq!(standings(&owner, &shared), standings(&third, &shared));
}

/// The lane-anchor rows `holder` holds, keyed as stored.
fn lane_anchors(holder: &TestAccount, scope: RoomScopeId) -> Vec<(Vec<u8>, Vec<u8>)> {
    index::index_rows(holder.app.store())
        .expect("read the index")
        .into_iter()
        .filter(|((table, _), _)| *table == RoomScopedIndexTable::LaneAnchors)
        .filter(|((_, key), _)| key.starts_with(scope.as_bytes()))
        .map(|((_, key), value)| (key, value))
        .collect()
}

/// AS-7 finding OR-8a: a lane's anchor row is written when its `OPENED` or
/// `ANCHORED` is effective at the moment it is stored (`IndexBatch::store`),
/// and never removed or added when a fork later changes that. Two peers holding
/// the same operations then hold different anchors by arrival order: the owner,
/// which stored the genuine `OPENED` before the forks, keeps its anchor; the
/// third peer, which stored two forks first, judged it equivocated on arrival
/// and wrote none. The anchors feed what a device loss holds of the lane
/// (`chain_anchors`) and whether a seed is anchored (`seed_anchored`), and the
/// live index no longer equals its rebuild.
#[test]
fn a_forked_lanes_anchor_rows_do_not_depend_on_arrival_order() {
    let owner = TestAccount::create("as7-or8a-owner");
    let member = TestAccount::create("as7-or8a-member");
    let third = TestAccount::create("as7-or8a-third");
    let (room_id, channel_id) = room_with_member(&owner, &member, &[&third]);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1_100)
        .expect("open the member's lane");
    // A greater genuine position puts the fork on this predecessor path,
    // rather than on an arbitrary same-sequence pair.
    let message = send(
        &member,
        room_id,
        channel_id,
        "the selected genuine tip",
        1_200,
    );
    let genuine = lane_operations_of(&member, room_id, channel_id, member.account_id());
    let opened = genuine
        .iter()
        .find(|operation| operation.unsigned.id_body.author_seq == 1)
        .expect("the member's OPENED")
        .unsigned
        .operation_id;
    let incarnation = membership(&member, room_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), incarnation);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    let forks: Vec<SignedRoomScopedOperation> = [[0x61; 32], [0x62; 32]]
        .into_iter()
        .map(|nonce| {
            forged_opened_by(
                &member,
                member.device(),
                room_id,
                channel_id,
                incarnation,
                1,
                None,
                nonce,
                Vec::new(),
            )
        })
        .collect();
    let expected: BTreeMap<_, _> = genuine
        .iter()
        .chain(&forks)
        .map(|operation| {
            (
                operation.unsigned.operation_id,
                hub_core::codec::encode_canonical_body(operation).unwrap(),
            )
        })
        .collect();
    import_governance(&owner, &third, room_id, channel_id);
    // The owner holds the genuine OPENED first, the third peer both forks first.
    let drain_budget = 32;
    for holder in [&owner, &third] {
        holder
            .app
            .scoped_room_runtime
            .index_knobs()
            .lower_budgets(12, drain_budget);
        holder.app.scoped_room_runtime.index_knobs().take_drains();
    }
    import(&member, &owner, room_id, genuine.clone());
    import(&member, &owner, room_id, forks.clone());
    import(&member, &third, room_id, forks);
    import(&member, &third, room_id, genuine);
    let equivocation = ContentStanding::NoEffect(ScopedRejectReason::Equivocation);
    assert_eq!(standing(&owner, opened), equivocation);
    assert_eq!(standing(&third, opened), equivocation);
    // Never-brick SP-6: above the forked position the chain is linear again,
    // but its anchor lies in the forked range, so the message stands
    // unanchored on both peers.
    let unanchored = ContentStanding::NoEffect(ScopedRejectReason::Unanchored);
    assert_eq!(standing(&owner, message.create_operation_id), unanchored);
    assert_eq!(standing(&third, message.create_operation_id), unanchored);
    for holder in [&owner, &third] {
        let held: BTreeMap<_, _> = authoring::fetch_scope_operations(holder.app.store(), scope)
            .unwrap()
            .iter()
            .map(|operation| {
                (
                    operation.unsigned.operation_id,
                    hub_core::codec::encode_canonical_body(operation).unwrap(),
                )
            })
            .collect();
        assert_eq!(
            held, expected,
            "both peers hold the exact same signed member-lane originals"
        );
        assert!(
            lane_anchors(holder, scope_id).is_empty(),
            "no equivocated OPENED may remain an anchor"
        );
    }
    assert_eq!(
        lane_anchors(&owner, scope_id),
        lane_anchors(&third, scope_id),
        "after the merge"
    );
    assert_index_rebuilds(&owner, room_id, "owner after fork loss");
    assert_index_rebuilds(&third, room_id, "third after fork loss");

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 2_000)
        .expect("the owner kicks the member");
    import_governance(&owner, &third, room_id, channel_id);
    // ADR 0066: the kick names no tip, so no OPENED comes back as an anchor.
    for holder in [&owner, &third] {
        assert_eq!(standing(holder, opened), equivocation);
        assert_eq!(standing(holder, message.create_operation_id), unanchored);
        assert!(lane_anchors(holder, scope_id).is_empty());
    }
    assert_index_rebuilds(&owner, room_id, "owner");
    assert_index_rebuilds(&third, room_id, "third");
    for holder in [&owner, &third] {
        let (largest, _) = holder.app.scoped_room_runtime.index_knobs().take_drains();
        assert!(
            largest <= drain_budget + 1,
            "bounded anchor fallout wrote {largest} rows"
        );
    }
}
