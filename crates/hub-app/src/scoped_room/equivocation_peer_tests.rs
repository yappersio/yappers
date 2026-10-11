//! AS-7 row 2, OR-8 (`docs/design/protocol-guarantees.md`): equivocation sent to
//! different peers. One device signs two operations at one lane position and each
//! honest peer first receives only one of them. After the peers merge, both show
//! the same verdicts: from the fork on neither branch keeps effect until a
//! statement picks one, and the retained hostile rows stay within their cap.

use super::*;
use crate::scoped_room::{ScopedRoomError, projection::ScopedProjectionError};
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
    assert_eq!(standings(&owner, &all), vec![equivocation; 3]);
    assert_eq!(standings(&third, &all), standings(&owner, &all));
    assert_index_rebuilds(&owner, room_id, "owner after the merge");
    assert_index_rebuilds(&third, room_id, "third after the merge");

    // A statement picks the genuine branch's tip; both peers follow it.
    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 2_000)
        .expect("the owner kicks the member");
    import_governance(&owner, &third, room_id, channel_id);
    let picked = vec![
        ContentStanding::Effective,
        equivocation,
        ContentStanding::Effective,
    ];
    assert_eq!(standings(&owner, &all), picked);
    assert_eq!(standings(&third, &all), picked);
    assert_index_rebuilds(&owner, room_id, "owner after the statement");
    assert_index_rebuilds(&third, room_id, "third after the statement");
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
        .partition(|(index, _)| index % 2 == 0);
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
    // A greater genuine position makes the signed loss statement select
    // this predecessor path, rather than an arbitrary same-sequence fork.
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
    assert_eq!(standing(&owner, message.create_operation_id), equivocation);
    assert_eq!(standing(&third, message.create_operation_id), equivocation);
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
    for holder in [&owner, &third] {
        assert_eq!(standing(holder, opened), ContentStanding::Effective);
        assert_eq!(
            standing(holder, message.create_operation_id),
            ContentStanding::Effective
        );
    }
    assert_eq!(
        lane_anchors(&owner, scope_id).len(),
        1,
        "the picked OPENED is restored as exactly one effective anchor"
    );
    for holder in [&owner, &third] {
        for (key, _) in lane_anchors(holder, scope_id) {
            let id = RoomOperationId::from_bytes(key[76..].try_into().unwrap());
            assert_eq!(standing(holder, id), ContentStanding::Effective);
        }
    }
    assert_eq!(
        lane_anchors(&owner, scope_id),
        lane_anchors(&third, scope_id),
        "once a statement has picked a tip on both"
    );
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

#[test]
fn a_legacy_ready_index_repairs_stale_fork_anchors_without_changing_originals_or_ciphertexts() {
    let owner = TestAccount::create("or8a-legacy-owner");
    let member = TestAccount::create("or8a-legacy-member");
    let (room, channel) = room_with_member(&owner, &member, &[]);
    let own = send(&owner, room, channel, "latest valid own cursor", 1_300);
    send(&member, room, channel, "retained encrypted source", 1_200);
    let originals = lane_operations_of(&member, room, channel, member.account_id());
    let incarnation = membership(&member, room, member.account_id());
    let scope = authoring::writer_scope(room, channel, member.account_id(), incarnation);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    import(&member, &owner, room, originals);
    let old_anchors = lane_anchors(&owner, scope_id);
    assert!(!old_anchors.is_empty());
    import(
        &member,
        &owner,
        room,
        vec![forked_opened(&member, room, channel, incarnation)],
    );
    assert!(lane_anchors(&owner, scope_id).is_empty());
    let before = authoring::fetch_scope_operations(owner.app.store(), scope).unwrap();
    let own_originals = lane_operations_of(&owner, room, channel, owner.account_id());
    let own_operation = own_originals
        .iter()
        .find(|operation| operation.unsigned.operation_id == own.create_operation_id)
        .unwrap();
    let own_chain = hub_store::RoomScopedDeliveryChain {
        room_id: room,
        scope_id: derive_room_scope_id(&own_operation.unsigned.id_body.scope).unwrap(),
        author_device_id: owner.device().device_id(),
        author_device_generation: owner.device().generation(),
    };
    owner
        .app
        .store()
        .raise_room_scoped_delivery_watermarks(&[(
            own_chain,
            own_operation.unsigned.id_body.author_seq,
        )])
        .unwrap();
    let marker_before = owner
        .app
        .store()
        .room_scoped_read_marker(owner.account_id(), room, channel)
        .unwrap()
        .unwrap();
    assert_eq!(marker_before.operation_id, own.create_operation_id);
    let watermark_before = owner
        .app
        .store()
        .room_scoped_delivery_watermarks(&[own_chain])
        .unwrap();
    let (late_start, late_end) = hub_store::late_unread_range(owner.account_id(), room, channel);
    let late_before = owner
        .app
        .store()
        .room_scoped_index_range(
            RoomScopedIndexTable::LateUnread,
            &late_start,
            &late_end,
            100,
        )
        .unwrap();
    assert!(
        !late_before.is_empty(),
        "foreign arrival behind the latest own position is retained"
    );
    let ciphertexts: Vec<_> = before
        .iter()
        .chain(&own_originals)
        .filter_map(|operation| object_of(&owner, operation))
        .map(|object| object.ciphertext)
        .collect();
    assert!(!ciphertexts.is_empty());
    let mut delta = hub_store::RoomScopedIndexDelta::for_room(room);
    for (key, value) in old_anchors {
        delta.put(RoomScopedIndexTable::LaneAnchors, &key, &value);
    }
    let mut meta = owner
        .app
        .store()
        .room_scoped_index_get(RoomScopedIndexTable::IndexMeta, room.as_bytes())
        .unwrap()
        .unwrap();
    meta[..4].copy_from_slice(&3u32.to_be_bytes());
    delta.put(RoomScopedIndexTable::IndexMeta, room.as_bytes(), &meta);
    owner.app.store().commit_room_scoped_index(&delta).unwrap();
    assert!(!index::index_ready(owner.app.store(), room));
    assert!(!lane_anchors(&owner, scope_id).is_empty());
    let TestAccount {
        _dir,
        app,
        identity,
        unlocked,
    } = owner;
    drop(unlocked);
    drop(app);
    let app = Arc::new(HubApp::open(Some(_dir.path())).unwrap());
    let unlocked = app
        .unlock_local_device_password(&VaultPassword::new("or8a-legacy-owner"), 3)
        .unwrap();
    let owner = TestAccount {
        _dir,
        app,
        identity,
        unlocked,
    };
    assert!(
        !index::index_ready(owner.app.store(), room),
        "old Ready marker remains pending after cold open"
    );
    let mut completed = false;
    for _ in 0..512 {
        owner
            .app
            .scoped_room_runtime
            .index_knobs()
            .take_upgrade_work();
        let result = owner.app.scoped_rooms().messages(
            owner.device(),
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        );
        assert!(
            owner
                .app
                .scoped_room_runtime
                .index_knobs()
                .take_upgrade_work()
                <= 8
        );
        match result {
            Ok(_) => {
                completed = true;
                break;
            }
            Err(ScopedProjectionError::Room(ScopedRoomError::Pending { .. })) => {}
            Err(error) => panic!("public legacy index read failed: {error:?}"),
        }
    }
    assert!(completed, "public reads finish the bounded derived upgrade");
    assert!(index::index_ready(owner.app.store(), room));
    assert!(lane_anchors(&owner, scope_id).is_empty());
    assert_eq!(
        authoring::fetch_scope_operations(owner.app.store(), scope).unwrap(),
        before
    );
    assert_eq!(
        before
            .iter()
            .chain(&own_originals)
            .filter_map(|operation| object_of(&owner, operation))
            .map(|object| object.ciphertext)
            .collect::<Vec<_>>(),
        ciphertexts
    );
    assert_eq!(
        lane_operations_of(&owner, room, channel, owner.account_id()),
        own_originals
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_read_marker(owner.account_id(), room, channel)
            .unwrap(),
        Some(marker_before)
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_delivery_watermarks(&[own_chain])
            .unwrap(),
        watermark_before
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_index_range(
                RoomScopedIndexTable::LateUnread,
                &late_start,
                &late_end,
                100
            )
            .unwrap(),
        late_before
    );
    assert_index_rebuilds(&owner, room, "repaired legacy Ready index");
}
