use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    governance::GovernanceRefsV1,
    ids::{AccountId, AccountViewId, MailboxInboxId},
    manifest::{ActiveDevicesV1, DeviceManifestV1, ManifestIdBodyV1, derive_manifest_id},
    view::{AccountViewIdBodyV1, AccountViewSnapshotV1, ContactViewV1, derive_account_view_id},
    wire::{ContactStateV1, WireVersionV1},
};

fn empty_manifest(account_id: AccountId) -> DeviceManifestV1 {
    let id_body = ManifestIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefsV1::new(Vec::new()).expect("heads"),
        active_devices: ActiveDevicesV1::new(Vec::new()).expect("devices"),
        mailbox_inbox_id: MailboxInboxId::from_bytes([2; 32]),
    };
    DeviceManifestV1 {
        version: WireVersionV1::new(),
        manifest_id: derive_manifest_id(&id_body).expect("manifest id"),
        id_body,
    }
}

fn body() -> AccountViewIdBodyV1 {
    let account_id = AccountId::from_bytes([1; 32]);
    AccountViewIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        manifest: empty_manifest(account_id),
        source_heads: BoundedVec::new(Vec::new()).expect("heads"),
        profile: None,
        contacts: BoundedVec::new(Vec::new()).expect("contacts"),
        activity: BoundedVec::new(Vec::new()).expect("activity"),
    }
}

#[test]
fn account_view_snapshot_round_trips_and_binds_exact_body() {
    let id_body = body();
    let snapshot = AccountViewSnapshotV1 {
        version: WireVersionV1::new(),
        view_id: derive_account_view_id(&id_body).expect("view id"),
        id_body,
    };
    let encoded = encode_canonical_body(&snapshot).expect("encode");
    assert_eq!(
        decode_canonical_body::<AccountViewSnapshotV1>(&encoded).expect("decode"),
        snapshot
    );

    let mut wrong = snapshot;
    wrong.view_id = AccountViewId::from_bytes([9; 32]);
    assert!(encode_canonical_body(&wrong).is_err());
}

#[test]
fn contact_state_evidence_invariants_fail_closed() {
    let mut id_body = body();
    id_body.contacts = BoundedVec::new(vec![ContactViewV1 {
        peer_account: AccountId::from_bytes([3; 32]),
        state: ContactStateV1::PENDING,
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
        (ContactStateV1::PENDING, 1),
        (ContactStateV1::IGNORED, 2),
        (ContactStateV1::ACCEPTED, 3),
        (ContactStateV1::BLOCKED, 4),
    ] {
        assert_eq!(state.code(), code);
        assert_eq!(ContactStateV1::from_code(code).expect("known"), state);
    }
    assert!(ContactStateV1::from_code(0).is_err());
    assert!(ContactStateV1::from_code(5).is_err());
}
