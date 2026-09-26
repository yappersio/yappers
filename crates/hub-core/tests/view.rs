use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    domain::SpaceDirectoryBootstrap,
    governance::GovernanceRefs,
    ids::{
        AccountId, AccountViewId, DeviceId, FriendRequestId, GovernanceOpId, IrohEndpointId,
        MailboxInboxId, ManifestId, OperationId, RelationshipEventId, RoomId, RoomOperationId,
    },
    limits::{SPACE_DIRECTORY_ROOMS, SPACE_DIRECTORY_VIEW_BYTES},
    manifest::{ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id},
    view::{
        AccountReductionIdBody, AccountReductionSnapshot, ActivityRetentionView, ContactView,
        ReducedContactView, RelationshipEventProvenance, SpaceDirectoryView, SpaceDirectoryViews,
        TrustedRelationshipLaneHead, derive_account_view_id,
    },
    wire::{ContactState, ReducedContactState, WireVersion},
};

fn empty_manifest(account_id: AccountId) -> DeviceManifest {
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).expect("heads"),
        active_devices: ActiveDevices::new(Vec::new()).expect("devices"),
        mailbox_inbox_id: MailboxInboxId::from_bytes([2; 32]),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).expect("manifest id"),
        id_body,
    }
}

fn body() -> AccountReductionIdBody {
    let account_id = AccountId::from_bytes([1; 32]);
    AccountReductionIdBody {
        version: WireVersion::new(),
        account_id,
        manifest: empty_manifest(account_id),
        source_heads: BoundedVec::new(Vec::new()).expect("heads"),
        profile: None,
        contacts: BoundedVec::new(Vec::new()).expect("contacts"),
        space_directory: BoundedVec::new(Vec::new()).expect("space directory"),
        activity_retention: None,
        activity: BoundedVec::new(Vec::new()).expect("activity"),
    }
}

#[test]
fn activity_retention_is_bound_and_validated_in_reduction_view() {
    let mut id_body = body();
    let without_retention = derive_account_view_id(&id_body).unwrap();
    id_body.activity_retention = Some(ActivityRetentionView {
        checkpoint_operation_id: OperationId::from_bytes([7; 32]),
        minimum_partition: 202_607,
        minimum_generation: 2,
    });
    let with_retention = derive_account_view_id(&id_body).unwrap();
    assert_ne!(without_retention, with_retention);

    id_body
        .activity_retention
        .as_mut()
        .unwrap()
        .minimum_generation = 0;
    assert!(encode_canonical_body(&id_body).is_err());
    id_body
        .activity_retention
        .as_mut()
        .unwrap()
        .minimum_generation = 1;
    id_body
        .activity_retention
        .as_mut()
        .unwrap()
        .minimum_partition = 202_613;
    assert!(encode_canonical_body(&id_body).is_err());
}

#[test]
fn account_view_snapshot_round_trips_and_binds_exact_body() {
    let id_body = body();
    let snapshot = AccountReductionSnapshot {
        version: WireVersion::new(),
        view_id: derive_account_view_id(&id_body).expect("view id"),
        id_body,
    };
    let encoded = encode_canonical_body(&snapshot).expect("encode");
    assert_eq!(
        decode_canonical_body::<AccountReductionSnapshot>(&encoded).expect("decode"),
        snapshot
    );

    let mut wrong = snapshot;
    wrong.view_id = AccountViewId::from_bytes([9; 32]);
    assert!(encode_canonical_body(&wrong).is_err());
}

fn hint(marker: u8) -> (AccountId, IrohEndpointId) {
    let endpoint_id = IrohEndpointId::from_bytes([marker.saturating_add(100); 32]);
    (AccountId::from_bytes([marker; 32]), endpoint_id)
}

fn directory_entry(room: u8, incarnation: u8, hints: u8) -> SpaceDirectoryView {
    SpaceDirectoryView {
        room_id: RoomId::from_bytes([room; 32]),
        membership_operation_id: RoomOperationId::from_bytes([incarnation; 32]),
        bootstrap: BoundedVec::new((1..=hints).map(hint).collect()).unwrap(),
        joined_at_ms: u64::from(room),
    }
}

#[test]
fn space_directory_view_shape_and_order_are_canonical() {
    let value = directory_entry(1, 2, 1);
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<SpaceDirectoryView>(&encoded).unwrap(),
        value
    );
    assert_eq!(
        <SpaceDirectoryView as hub_core::codec::CanonicalBody>::BODY_NAME,
        "space-directory-view-v1"
    );

    let mut maximal = directory_entry(1, 2, 4);
    maximal.joined_at_ms = u64::MAX;
    assert_eq!(
        encode_canonical_body(&maximal).unwrap().len(),
        SPACE_DIRECTORY_VIEW_BYTES
    );
    assert!(SpaceDirectoryBootstrap::new((1..=5).map(hint).collect()).is_err());

    let mut id_body = body();
    let unsorted = vec![directory_entry(2, 1, 0), directory_entry(1, 1, 0)];
    id_body.space_directory = BoundedVec::new(unsorted).unwrap();
    assert!(encode_canonical_body(&id_body).is_err());

    let mut id_body = body();
    let duplicate = vec![directory_entry(1, 1, 0), directory_entry(1, 1, 1)];
    id_body.space_directory = BoundedVec::new(duplicate).unwrap();
    assert!(encode_canonical_body(&id_body).is_err());

    // Two live incarnations of one room are two entries.
    let mut id_body = body();
    let incarnations = vec![directory_entry(1, 1, 0), directory_entry(1, 2, 0)];
    id_body.space_directory = BoundedVec::new(incarnations).unwrap();
    assert!(encode_canonical_body(&id_body).is_ok());

    assert!(encode_canonical_body(&directory_entry(1, 0, 0)).is_err());
    assert!(encode_canonical_body(&directory_entry(0, 1, 0)).is_err());

    let mut unsorted_hints = directory_entry(1, 1, 2);
    let mut hints = unsorted_hints.bootstrap.into_inner();
    hints.reverse();
    unsorted_hints.bootstrap = BoundedVec::new(hints).unwrap();
    assert!(encode_canonical_body(&unsorted_hints).is_err());

    let mut zero_hint = directory_entry(1, 1, 0);
    let zero_endpoint = IrohEndpointId::from_bytes([0; 32]);
    let zero_hints = vec![(AccountId::from_bytes([1; 32]), zero_endpoint)];
    zero_hint.bootstrap = BoundedVec::new(zero_hints).unwrap();
    assert!(encode_canonical_body(&zero_hint).is_err());

    let at_limit = (0..SPACE_DIRECTORY_ROOMS)
        .map(|index| {
            let mut room = [0_u8; 32];
            room[..4].copy_from_slice(&u32::try_from(index + 1).unwrap().to_be_bytes());
            let mut entry = directory_entry(1, 1, 0);
            entry.room_id = RoomId::from_bytes(room);
            entry
        })
        .collect::<Vec<_>>();
    let mut id_body = body();
    id_body.space_directory = SpaceDirectoryViews::new(at_limit.clone()).unwrap();
    assert!(encode_canonical_body(&id_body).is_ok());
    let mut over_limit = at_limit;
    over_limit.push(directory_entry(u8::MAX, 1, 0));
    assert!(SpaceDirectoryViews::new(over_limit).is_err());
}

#[test]
fn contact_state_evidence_invariants_fail_closed() {
    let mut id_body = body();
    id_body.contacts = BoundedVec::new(vec![ReducedContactView {
        peer_account: AccountId::from_bytes([3; 32]),
        state: ReducedContactState::PENDING,
        request_id: None,
        requested_operation_id: None,
        accepted_operation_id: None,
        decision_operation_id: None,
    }])
    .expect("contacts");
    assert!(encode_canonical_body(&id_body).is_err());
}

#[test]
fn contact_state_codes_are_exact_and_closed() {
    for (state, code) in [
        (ReducedContactState::PENDING, 1),
        (ReducedContactState::IGNORED, 2),
        (ReducedContactState::ACCEPTED, 3),
        (ReducedContactState::BLOCKED, 4),
    ] {
        assert_eq!(state.code(), code);
        assert_eq!(ReducedContactState::from_code(code).expect("known"), state);
    }
    assert!(ReducedContactState::from_code(0).is_err());
    assert!(ReducedContactState::from_code(5).is_err());
}

fn provenance(marker: u8, event_account: AccountId) -> RelationshipEventProvenance {
    RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: RelationshipEventId::from_bytes([marker; 32]),
        event_account,
        author_manifest_id: ManifestId::from_bytes([marker.wrapping_add(1); 32]),
        governance_heads: BoundedVec::new(vec![GovernanceOpId::from_bytes([marker; 32])]).unwrap(),
        freeze_governance_ids: BoundedVec::new(Vec::new()).unwrap(),
    }
}

#[test]
fn relationship_view_bodies_round_trip() {
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let head = TrustedRelationshipLaneHead {
        version: WireVersion::new(),
        event_account: local,
        peer_account: peer,
        device_id: DeviceId::from_bytes([3; 32]),
        device_generation: 1,
        lane_seq: 4,
        event_id: RelationshipEventId::from_bytes([4; 32]),
    };
    let head_bytes = encode_canonical_body(&head).unwrap();
    assert_eq!(
        decode_canonical_body::<TrustedRelationshipLaneHead>(&head_bytes).unwrap(),
        head
    );

    let contact = ContactView {
        version: WireVersion::new(),
        peer_account: peer,
        state: ContactState::ACCEPTED,
        request_id: Some(FriendRequestId::from_bytes([5; 16])),
        requested: Some(provenance(6, peer)),
        accepted: Some(provenance(7, local)),
        private_policy_operation_id: None,
    };
    let bytes = encode_canonical_body(&contact).unwrap();
    assert_eq!(
        decode_canonical_body::<ContactView>(&bytes).unwrap(),
        contact
    );
}

#[test]
fn relationship_view_shapes_fail_closed() {
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let policy = OperationId::from_bytes([9; 32]);
    for contact in [
        ContactView {
            version: WireVersion::new(),
            peer_account: peer,
            state: ContactState::PENDING,
            request_id: Some(FriendRequestId::from_bytes([3; 16])),
            requested: Some(provenance(4, peer)),
            accepted: None,
            private_policy_operation_id: None,
        },
        ContactView {
            version: WireVersion::new(),
            peer_account: peer,
            state: ContactState::IGNORED,
            request_id: Some(FriendRequestId::from_bytes([3; 16])),
            requested: Some(provenance(4, peer)),
            accepted: None,
            private_policy_operation_id: Some(policy),
        },
        ContactView {
            version: WireVersion::new(),
            peer_account: peer,
            state: ContactState::BLOCKED,
            request_id: None,
            requested: None,
            accepted: None,
            private_policy_operation_id: Some(policy),
        },
    ] {
        assert!(encode_canonical_body(&contact).is_ok());
    }

    let mut invalid = provenance(5, local);
    let duplicate = GovernanceOpId::from_bytes([5; 32]);
    invalid.governance_heads = BoundedVec::new(vec![duplicate, duplicate]).unwrap();
    assert!(encode_canonical_body(&invalid).is_err());

    let invalid_contact = ContactView {
        version: WireVersion::new(),
        peer_account: peer,
        state: ContactState::BLOCKED,
        request_id: Some(FriendRequestId::from_bytes([3; 16])),
        requested: None,
        accepted: None,
        private_policy_operation_id: Some(policy),
    };
    assert!(encode_canonical_body(&invalid_contact).is_err());
}
