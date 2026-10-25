//! P-RANGED-HISTORY part 1: a device holding a writer-lane chain from a
//! floor admits what rests below it, extends the floor down by the hash
//! link one operation at a time, judges every operation it holds as a
//! device holding the whole chain does, and its closure walks stop at the
//! floor.

use hub_core::{
    ids::{DeviceId, RoomScopeId},
    room_scope::derive_room_scope_id,
};
use hub_store::RoomScopedLaneFloor;

use super::*;

/// `owner`'s writer-lane chain in `channel_id` as `owner` stores it, by
/// position, with each message's channel object.
fn owner_chain(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<(SignedRoomScopedOperation, Vec<RoomScopedAdmissionObject>)> {
    let lane = channel_lane(owner, room_id, channel_id, owner.account_id());
    let writer = authoring::writer_scope(room_id, channel_id, owner.account_id(), lane);
    let mut operations =
        authoring::fetch_scope_operations(owner.app.store(), writer).expect("read the lane");
    operations.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    operations
        .into_iter()
        .map(|operation| {
            let mut objects = Vec::new();
            if operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE {
                let publication =
                    decode_scoped_channel_publication(&operation).expect("decode publication");
                let object_id = derive_channel_object_commitment_digest(&publication.commitment)
                    .expect("derive object id");
                objects.extend(
                    owner
                        .app
                        .store()
                        .room_scoped_object(object_id)
                        .expect("read object"),
                );
            }
            (operation, objects)
        })
        .collect()
}

/// The chain key of `operation`: its lane scope, device and generation.
fn chain_of(operation: &SignedRoomScopedOperation) -> (RoomScopeId, DeviceId, u32) {
    let body = &operation.unsigned.id_body;
    (
        derive_room_scope_id(&body.scope).expect("derive the lane scope"),
        body.author_device_id,
        body.author_device_generation,
    )
}

/// The member holds the owner's chain from a floor at its newest message:
/// that message, whose previous lies below the floor, is admitted; an
/// operation two below the floor waits; the one just below extends the
/// floor down, which releases the one below it in turn; and the member
/// shows each message as the owner does. Its closure walk of the lane
/// stops at the floor.
#[test]
fn a_floored_chain_admits_from_its_floor_and_extends_it_down_by_the_hash_link() {
    let owner = TestAccount::create("rh-floor-owner");
    let member = TestAccount::create("rh-floor-member");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    for (index, at) in [2_000, 2_100, 2_200].into_iter().enumerate() {
        rooms
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                &format!("floor {index}"),
                at,
            )
            .expect("send a message");
    }
    let chain = owner_chain(&owner, room_id, channel_id);
    let [
        ..,
        (first, first_objects),
        (second, second_objects),
        (third, third_objects),
    ] = chain.as_slice()
    else {
        panic!("the owner's lane holds three messages and what precedes them");
    };
    let (lane_scope, device, generation) = chain_of(third);
    let store = member.app.store();
    store
        .set_room_scoped_lane_floor(
            lane_scope,
            device,
            generation,
            RoomScopedLaneFloor::at(third),
        )
        .expect("set the floor");

    let import = |operation: &SignedRoomScopedOperation, objects: &[RoomScopedAdmissionObject]| {
        member
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![operation.clone()], objects.to_vec())
            .expect("import an operation")
    };
    // Resting on what lies below the floor, the floor's own operation is
    // admitted.
    let report = import(third, third_objects);
    assert_eq!(report.admitted, vec![third.unsigned.operation_id]);
    // The member's closure walk of the lane stops at the floor instead of
    // failing on what lies below it.
    let lane = channel_lane(&owner, room_id, channel_id, owner.account_id());
    let writer = authoring::writer_scope(room_id, channel_id, owner.account_id(), lane);
    let walked = authoring::fetch_scope_operations(store, writer).expect("walk the lane");
    assert!(
        walked
            .iter()
            .any(|operation| operation.unsigned.operation_id == third.unsigned.operation_id)
    );
    assert!(
        walked
            .iter()
            .all(|operation| operation.unsigned.operation_id != second.unsigned.operation_id)
    );
    // Two below the floor, an operation waits for the one between.
    let report = import(first, first_objects);
    assert_eq!(
        report
            .pending
            .iter()
            .map(|pending| pending.operation_id)
            .collect::<Vec<_>>(),
        vec![first.unsigned.operation_id]
    );
    // The one the floor's operation names as previous extends the floor;
    // the one below it, asked again, then extends it once more.
    let report = import(second, second_objects);
    assert!(report.admitted.contains(&second.unsigned.operation_id));
    let report = import(first, first_objects);
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(
        store
            .room_scoped_lane_floor(lane_scope, device, generation)
            .expect("read the floor"),
        RoomScopedLaneFloor::at(first)
    );

    // Floors are never part of a verdict: the member shows each message as
    // the owner, who holds the whole chain, does.
    for operation in [first, second, third] {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
            continue;
        }
        let shown = |account: &TestAccount| {
            account
                .app
                .scoped_rooms()
                .scoped_message_view(
                    account.device(),
                    room_id,
                    channel_id,
                    operation.unsigned.operation_id,
                )
                .expect("read the message")
                .map(|view| view.content)
        };
        assert!(shown(&owner).is_some());
        assert_eq!(shown(&member), shown(&owner));
    }
}
