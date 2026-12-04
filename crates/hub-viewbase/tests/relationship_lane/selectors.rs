//! ADR 0013 with ADR 0065: the per-pair selector bound counts live device generations only.
use hub_viewbase::{RelationshipDirectionInput, reduce_relationship_direction};

use super::*;

/// Forty device generations write toward one peer over the account's life, each removed (its
/// lane frozen at its head by a signed removal) before the next is added. The direction keeps
/// every lane's frozen prefix and is never denied; before ADR 0065 the 33rd lane denied it for
/// good. Thirty-three live generations at once still deny it.
#[test]
fn forty_removed_device_generations_never_deny_the_direction() {
    let fixture = Fixture::new();
    let account = fixture.root.account_id();
    let mut operations = vec![fixture.authorize.clone()];
    let mut catalog = fixture.catalog.clone();
    let mut lanes = Vec::new();
    let mut parent = governance_id(&fixture.authorize);
    let mut height = 0_u64;
    let mut written = Vec::new();
    for index in 0..40_u8 {
        let device = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [
                    [100 + index; 32],
                    [150 + index; 32],
                    [200 + (index % 50); 32],
                ],
                index: 0,
            },
        )
        .unwrap();
        height += 1;
        let authorize = fixture
            .root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([100 + index; 32]),
                refs([parent]),
                height,
            )
            .unwrap();
        operations.push(authorize.clone());
        let governance = validate_complete_governance(account, &operations).unwrap();
        let manifest = governance.reduction().manifest.clone().unwrap();
        catalog.validate_and_insert(&manifest, &operations).unwrap();

        let selected = RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([index; 16]),
            peer_account: fixture.peer,
            accepted_event_id: RelationshipEventId::from_bytes([199; 32]),
        };
        let body = RelationshipEventIdBody {
            ext: hub_core::relationship::RelationshipEventIdExtensions::at(
                hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                0,
                None,
            ),
            version: WireVersion::new(),
            account_id: account,
            peer_account: fixture.peer,
            author_device_id: device.device_id(),
            author_device_generation: 1,
            author_manifest_id: manifest.manifest_id,
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(vec![RelationshipEventId::from_bytes(
                [199; 32],
            )])
            .unwrap(),
            created_at_ms: u64::from(index),
            event_kind: RelationshipEventKind::CONTACT_REMOVED,
            event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
        };
        let event = device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&body).unwrap(),
                id_body: body,
            })
            .unwrap();
        let head = RelationshipLaneHead {
            version: WireVersion::new(),
            account_id: account,
            device_id: device.device_id(),
            device_generation: 1,
            incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            peer_account: fixture.peer,
            lane_seq: 1,
            event_id: id(&event),
        };
        let map = RelationshipLaneMap::from_heads(std::slice::from_ref(&head)).unwrap();
        height += 1;
        let revoke = fixture
            .root
            .revoke_device_with_lanes(
                device.device_id(),
                1,
                u64::from(index) + 1,
                Some(OperationId::from_bytes([index + 1; 32])),
                map.root(),
                None,
                refs([governance_id(&authorize)]),
                height,
                1,
            )
            .unwrap();
        parent = governance_id(&revoke);
        let key = derive_relationship_lane_map_key(&head.key_body()).unwrap();
        let opening = RelationshipLaneFreezeOpening {
            version: WireVersion::new(),
            revoke_governance_op_id: governance_id(&revoke),
            map_key: key,
            lane_head: head,
            proof: map.opening(key).unwrap(),
        };
        operations.push(revoke);
        written.push((device.device_id(), event, opening));
    }
    let governance = validate_complete_governance(account, &operations).unwrap();
    for (device_id, event, opening) in &written {
        let lane = reduce_relationship_lane(RelationshipLaneInput {
            selector: RelationshipLaneSelector {
                event_account: account,
                peer_account: fixture.peer,
                device_id: *device_id,
                device_generation: 1,
                incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            },
            governance: &governance,
            events: std::slice::from_ref(event),
            freeze_openings: std::slice::from_ref(opening),
            manifests: &catalog,
        })
        .unwrap();
        assert_eq!(
            lane.effective_freezes().len(),
            1,
            "the removal froze the lane"
        );
        assert_eq!(accepted_ids(&lane), vec![id(event)]);
        lanes.push(lane);
    }
    let reduction = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: account,
        peer_account: fixture.peer,
        lanes: &lanes,
        requests: &[],
    })
    .unwrap();
    assert!(!reduction.denied());
    assert_eq!(reduction.accepted().len(), 40);
    assert_eq!(reduction.heads().len(), 40);
}
