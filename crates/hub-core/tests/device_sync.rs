use hub_core::{
    codec::{decode_canonical_body_v2, encode_canonical_body_v2},
    device_sync::{AutomergeMessageBytes, SyncBudget, SyncErrorDetail, SyncHeads},
    device_sync::{
        AutomergeSyncMessage, DeviceSyncBody, DeviceSyncRecord, SyncOpen, SyncSessionClose,
        SyncSessionError,
    },
    document_v2::{RelationshipDocumentIdBodyV1, SyncDocumentDescriptorV2},
    ids::{AccountId, DeviceId, ManifestId},
    wire::{DeviceSyncErrorCode, DeviceSyncRecordKind, WireVersionV1},
};

fn relationship_open() -> SyncOpen {
    let account = AccountId::from_bytes([1; 32]);
    let descriptor = SyncDocumentDescriptorV2::relationship_v1(RelationshipDocumentIdBodyV1 {
        version: WireVersionV1::new(),
        owner_account: account,
        peer_account: AccountId::from_bytes([2; 32]),
        generation: 1,
    });
    SyncOpen {
        version: WireVersionV1::new(),
        document_id: descriptor.derive_document_id().unwrap(),
        document: descriptor,
        account_id: account,
        manifest_id: ManifestId::from_bytes([3; 32]),
        device_id: DeviceId::from_bytes([4; 32]),
        device_generation: 1,
        advertised_heads: SyncHeads::new(vec![[5; 32], [6; 32]]).unwrap(),
        budget: SyncBudget::profile_maximum(),
    }
}

#[test]
fn carrier_round_trips_every_selected_record() {
    let open = relationship_open();
    let message = AutomergeSyncMessage {
        version: WireVersionV1::new(),
        message: AutomergeMessageBytes::new(vec![7, 8]).unwrap(),
    };
    let close = SyncSessionClose {
        version: WireVersionV1::new(),
    };
    let error = SyncSessionError {
        version: WireVersionV1::new(),
        error_code: DeviceSyncErrorCode::PROTOCOL,
        detail: SyncErrorDetail::new("invalid sync state".to_owned()).unwrap(),
    };
    let records = [
        DeviceSyncRecord::from_sync_open(&open).unwrap(),
        DeviceSyncRecord::from_automerge_message(&message).unwrap(),
        DeviceSyncRecord::from_session_close(&close).unwrap(),
        DeviceSyncRecord::from_session_error(&error).unwrap(),
    ];
    for record in records {
        let carrier = DeviceSyncBody::from_record(&record).unwrap();
        let bytes = encode_canonical_body_v2(&carrier).unwrap();
        let decoded = decode_canonical_body_v2::<DeviceSyncBody>(&bytes).unwrap();
        assert_eq!(decoded.decode_record().unwrap(), record);
    }
}

#[test]
fn record_kind_and_schema_bind_selected_payload() {
    let mut wrong_kind = DeviceSyncRecord::from_sync_open(&relationship_open()).unwrap();
    wrong_kind.record_kind = DeviceSyncRecordKind::SESSION_CLOSE;
    assert!(encode_canonical_body_v2(&wrong_kind).is_err());

    let mut wrong_schema = DeviceSyncRecord::from_sync_open(&relationship_open()).unwrap();
    wrong_schema.schema_version = 2;
    assert!(encode_canonical_body_v2(&wrong_schema).is_err());

    let record = DeviceSyncRecord::from_sync_open(&relationship_open()).unwrap();
    let mut wrong_carrier = DeviceSyncBody::from_record(&record).unwrap();
    wrong_carrier.schema_version = 2;
    assert!(encode_canonical_body_v2(&wrong_carrier).is_err());
}

#[test]
fn budget_accepts_maximum_and_rejects_zero_or_overflow() {
    let maximum = SyncBudget::profile_maximum();
    maximum.validate().unwrap();
    for budget in [
        SyncBudget {
            max_message_bytes: 0,
            ..maximum
        },
        SyncBudget {
            max_message_bytes: maximum.max_message_bytes + 1,
            ..maximum
        },
        SyncBudget {
            max_session_bytes: maximum.max_session_bytes + 1,
            ..maximum
        },
        SyncBudget {
            max_session_changes: maximum.max_session_changes + 1,
            ..maximum
        },
        SyncBudget {
            max_session_duration_ms: maximum.max_session_duration_ms + 1,
            ..maximum
        },
    ] {
        assert!(budget.validate().is_err());
    }
}

#[test]
fn open_rejects_wrong_owner_and_unsorted_heads() {
    let mut open = relationship_open();
    open.account_id = AccountId::from_bytes([9; 32]);
    assert!(encode_canonical_body_v2(&open).is_err());

    let mut open = relationship_open();
    open.advertised_heads = SyncHeads::new(vec![[6; 32], [5; 32]]).unwrap();
    assert!(encode_canonical_body_v2(&open).is_err());
}
