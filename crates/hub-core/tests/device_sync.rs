#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    device_sync::{AutomergeMessageBytes, SyncBudget, SyncErrorDetail, SyncHeads},
    device_sync::{
        AutomergeSyncMessage, DeviceSyncBody, DeviceSyncRecord, SyncOpen, SyncSessionClose,
        SyncSessionError,
    },
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
    ids::{AccountId, DeviceId, ManifestId},
    wire::{
        DeviceSyncErrorCode, DeviceSyncRecordKind, DocumentKind, SyncDocumentDescriptorKind,
        WireVersion,
    },
};

fn account_open() -> SyncOpen {
    let account = AccountId::from_bytes([1; 32]);
    let descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    });
    SyncOpen {
        ext: Default::default(),
        version: WireVersion::new(),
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

fn relationship_open() -> SyncOpen {
    let account = AccountId::from_bytes([1; 32]);
    let descriptor = SyncDocumentDescriptor::relationship(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: account,
        peer_account: AccountId::from_bytes([2; 32]),
        generation: 1,
    });
    SyncOpen {
        ext: Default::default(),
        version: WireVersion::new(),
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
        ext: Default::default(),
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(vec![7, 8]).unwrap(),
    };
    let close = SyncSessionClose {
        ext: Default::default(),
        version: WireVersion::new(),
    };
    let error = SyncSessionError {
        ext: Default::default(),
        version: WireVersion::new(),
        error_code: DeviceSyncErrorCode::PROTOCOL,
        detail: SyncErrorDetail::new("invalid sync state".to_owned()).unwrap(),
    };
    let records = [
        DeviceSyncRecord::from_sync_open(&open).unwrap(),
        DeviceSyncRecord::from_automerge_message(&message).unwrap(),
        DeviceSyncRecord::from_session_close(&close).unwrap(),
        DeviceSyncRecord::from_session_error(&error).unwrap(),
    ];
    encode_canonical_body(&open).unwrap();
    encode_canonical_body(&message).unwrap();
    encode_canonical_body(&close).unwrap();
    encode_canonical_body(&error).unwrap();
    for record in records {
        encode_canonical_body(&record).unwrap();
        let carrier = DeviceSyncBody::from_record(&record).unwrap();
        let bytes = encode_canonical_body(&carrier).unwrap();
        let decoded = decode_canonical_body::<DeviceSyncBody>(&bytes).unwrap();
        assert_eq!(decoded.decode_record().unwrap(), record);
    }
}

#[test]
fn record_kind_and_schema_bind_selected_payload() {
    let mut wrong_kind = DeviceSyncRecord::from_sync_open(&relationship_open()).unwrap();
    wrong_kind.record_kind = DeviceSyncRecordKind::SESSION_CLOSE;
    assert!(encode_canonical_body(&wrong_kind).is_err());

    let mut wrong_schema = DeviceSyncRecord::from_sync_open(&relationship_open()).unwrap();
    wrong_schema.schema_version = 2;
    assert!(encode_canonical_body(&wrong_schema).is_err());

    let record = DeviceSyncRecord::from_sync_open(&relationship_open()).unwrap();
    let mut wrong_carrier = DeviceSyncBody::from_record(&record).unwrap();
    wrong_carrier.schema_version = 2;
    assert!(encode_canonical_body(&wrong_carrier).is_err());
}

/// FC-06: a raised advertised budget is accepted and clamped to the local profile by the
/// session's `min(local, remote)` negotiation.
#[test]
fn budget_accepts_maximum_and_a_higher_peer_budget_and_rejects_zero() {
    let maximum = SyncBudget::profile_maximum();
    maximum.validate().unwrap();
    let raised = SyncBudget {
        max_message_bytes: maximum.max_message_bytes.saturating_add(1),
        max_session_bytes: maximum.max_session_bytes.saturating_add(1),
        max_session_changes: maximum.max_session_changes.saturating_add(1),
        max_session_duration_ms: maximum.max_session_duration_ms.saturating_add(1),
    };
    raised.validate().unwrap();
    assert_eq!(
        SyncBudget {
            max_message_bytes: maximum.max_message_bytes.min(raised.max_message_bytes),
            max_session_bytes: maximum.max_session_bytes.min(raised.max_session_bytes),
            max_session_changes: maximum.max_session_changes.min(raised.max_session_changes),
            max_session_duration_ms: maximum
                .max_session_duration_ms
                .min(raised.max_session_duration_ms),
        },
        maximum
    );
    for budget in [
        SyncBudget {
            max_message_bytes: 0,
            ..maximum
        },
        SyncBudget {
            max_session_bytes: 0,
            ..maximum
        },
        SyncBudget {
            max_session_changes: 0,
            ..maximum
        },
        SyncBudget {
            max_session_duration_ms: 0,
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
    assert!(encode_canonical_body(&open).is_err());

    let mut open = relationship_open();
    open.advertised_heads = SyncHeads::new(vec![[6; 32], [5; 32]]).unwrap();
    assert!(encode_canonical_body(&open).is_err());
}

#[test]
fn an_unknown_document_kind_with_an_account_body_is_unknown_not_an_account_open() {
    let open = account_open();
    assert_eq!(
        decode_canonical_body::<SyncOpen>(&encode_canonical_body(&open).unwrap()).unwrap(),
        open
    );

    let mut unknown = open;
    unknown.document.descriptor_kind = SyncDocumentDescriptorKind::from_code(3).unwrap();
    let mut bytes = postcard::to_allocvec(&unknown).unwrap();
    assert_eq!(
        bytes.pop(),
        Some(0),
        "the empty sync-open extension is absent from the canonical encoding"
    );
    assert!(matches!(
        decode_canonical_body::<SyncOpen>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
    ));
}

#[test]
fn a_newer_error_code_decodes_for_the_generic_remote_error() {
    // An error code a newer peer adds still ends the session as an error, never a malformed
    // record; the reader maps a code it does not know to its generic remote error.
    let error = SyncSessionError {
        ext: Default::default(),
        version: WireVersion::new(),
        error_code: DeviceSyncErrorCode::from_code(99).unwrap(),
        detail: SyncErrorDetail::new("newer refusal".to_owned()).unwrap(),
    };
    let bytes = encode_canonical_body(&error).unwrap();
    let decoded = decode_canonical_body::<SyncSessionError>(&bytes).unwrap();
    assert!(!decoded.error_code.is_known());
    assert_eq!(decoded, error);
    assert!(decode_canonical_body::<SyncSessionError>(&bytes[..bytes.len() - 1]).is_err());
}
