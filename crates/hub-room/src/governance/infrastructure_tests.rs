use super::*;
use hub_core::{bounded::BoundedString, space_infrastructure::RoomSpaceInfrastructureSetAction};

fn pins(urls: &[&str]) -> RoomScopedControlAction {
    RoomScopedControlAction::space_infrastructure_set(&RoomSpaceInfrastructureSetAction {
        version: WireVersion::new(),
        relays: BoundedVec::new(
            urls.iter()
                .map(|url| BoundedString::new((*url).into()).unwrap())
                .collect(),
        )
        .unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

#[test]
fn relay_pins_require_current_manage_space_authority() {
    let cast = cast();
    let mut story = Story::new(&cast, 920, member_bits());
    let (member, third) = join_both(&mut story);
    story.tick();
    let owner = story.space_record(0, &pins(&["https://Owner.Example"]), vec![third]);
    story.tick();
    let stranger = story.space_record(4, &pins(&["https://member.example"]), vec![owner]);
    let role = story.define_role(0, RoomPermissions::MANAGE_SPACE, vec![owner]);
    let assignment = story.assign(0, role, MEMBER, member, vec![role]);
    story.tick();
    let manager = story.space_record(2, &pins(&["https://manager.example"]), vec![assignment]);
    let removed = story.unassign(0, assignment, vec![manager]);
    story.tick();
    let revoked = story.space_record(2, &pins(&["https://revoked.example"]), vec![removed]);
    let result = assert_order_independent(&story, 920);
    assert_eq!(verdict(&result, owner), GovernanceVerdict::Effective);
    assert_eq!(verdict(&result, manager), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&result, stranger),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::SpaceInfrastructurePermissionDenied
        ))
    );
    assert_eq!(
        verdict(&result, revoked),
        GovernanceVerdict::NoEffect(ScopedRejectReason::PermissionRevoked)
    );
    assert_eq!(
        result.state().infrastructure().unwrap().relays.as_slice()[0].as_str(),
        "https://manager.example"
    );
}

#[test]
fn relay_pins_converge_clear_and_survive_superseded_record_pruning() {
    let cast = cast();
    let mut story = Story::new(&cast, 921, member_bits());
    let (_, joined) = join_both(&mut story);
    let prefix = story.inputs().len();
    story.tick();
    let first = story.space_record(0, &pins(&["https://first.example"]), vec![joined]);
    story.tick();
    let concurrent = story.space_record(1, &pins(&["https://second.example"]), vec![joined]);
    let expected = evaluate(&story.inputs()).state().infrastructure().cloned();
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let inputs = story.inputs();
        let branches = [&inputs[0], &inputs[prefix], &inputs[prefix + 1]];
        let mut arrival = order.map(|index| branches[index].clone()).to_vec();
        arrival.extend_from_slice(&inputs[1..prefix]);
        let result = evaluate(&arrival);
        assert_eq!(result.state().infrastructure(), expected.as_ref());
    }
    story.tick();
    let cleared = story.space_record(0, &pins(&[]), vec![first, concurrent]);
    let full = assert_order_independent(&story, 921);
    assert!(full.state().infrastructure().unwrap().relays.is_empty());
    assert_eq!(fold(&story).infrastructure(), full.state().infrastructure());
    let digest = full
        .checkpoint_digest_at(story.space(), &[cleared])
        .unwrap();
    assert_eq!(digest.stub_count, 2);
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(BTreeMap::from([
        (first, full.stub(first).unwrap()),
        (concurrent, full.stub(concurrent).unwrap()),
    ]));
    pruned.insert(
        story
            .inputs()
            .into_iter()
            .filter(|input| ![first, concurrent].contains(&input.operation.unsigned.operation_id))
            .collect(),
    );
    assert_eq!(
        pruned.state().infrastructure(),
        full.state().infrastructure()
    );
    assert_eq!(
        pruned.state().canonical_checkpoint_state_entries(None),
        full.state().canonical_checkpoint_state_entries(None)
    );
    assert_eq!(pruned.state().member_count(), 3);
}
