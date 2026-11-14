use hub_core::{
    limits::CONTENT_TYPE_ASCII_BYTES,
    wire::{
        ActivityDirection, AudioRejectReason, AudioScopeKind, AudioStopReason, BackupBuddyOutcome,
        BackupBuddyRequestKind, CapabilitySecret, ContactState, ContentKeyCiphertext, ContentType,
        ContentTypeError, DescriptorCarrierKind, DeviceCatalogKind, DeviceOperationKind,
        DeviceSyncCarrierKind, DeviceSyncErrorCode, DeviceSyncRecordKind, DocumentKind,
        Ed25519PublicKey, Ed25519Signature, FriendDecisionKind, FriendSubmissionSecret,
        GovernanceActionKind, HpkeEncapsulation, HubCardGovernanceBootstrapPurpose,
        HubCardGovernanceBootstrapRequestNonce, KeyWrapSuite, ManifestRefreshKind, PacketKind,
        PacketNonce, PairingCarrierKind, PairingMode, PairingNonce, PairingRecoveryPurpose,
        PayloadClass, PeerGovernanceKind, PrivateRelationshipPolicyCode, ReceiptStatus,
        RecoveryCapability, RelationshipEventKind, ScopeKind, SpaceDirectoryLeftReason,
        SparseMerkleRoot, SparseMerkleSiblingKind, SyncDocumentDescriptorKind,
        WrappedKeyCiphertext, X25519PublicKey, derive_capability_id, derive_encryption_key_id,
    },
};
use serde::{Serialize, de::DeserializeOwned};

fn assert_fixed_shape<T>(value: T, expected: &[u8])
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let encoded = postcard::to_allocvec(&value).expect("fixed value should encode");
    assert_eq!(encoded, expected);
    let decoded = postcard::from_bytes::<T>(&encoded).expect("fixed value should decode");
    assert_eq!(decoded, value);
}

#[test]
fn fixed_byte_newtypes_have_exact_postcard_shape() {
    assert_fixed_shape(Ed25519PublicKey::from_bytes([1; 32]), &[1; 32]);
    assert_fixed_shape(Ed25519Signature::from_bytes([2; 64]), &[2; 64]);
    assert_fixed_shape(X25519PublicKey::from_bytes([3; 32]), &[3; 32]);
    assert_fixed_shape(PacketNonce::from_bytes([4; 24]), &[4; 24]);
    assert_fixed_shape(HpkeEncapsulation::from_bytes([5; 32]), &[5; 32]);
    assert_fixed_shape(WrappedKeyCiphertext::from_bytes([6; 48]), &[6; 48]);
    assert_fixed_shape(ContentKeyCiphertext::from_bytes([6; 48]), &[6; 48]);
    assert_fixed_shape(FriendSubmissionSecret::from_bytes([7; 16]), &[7; 16]);
    assert_fixed_shape(RecoveryCapability::from_bytes([8; 32]), &[8; 32]);
    assert_fixed_shape(SparseMerkleRoot::from_bytes([8; 32]), &[8; 32]);
    assert_fixed_shape(PairingNonce::from_bytes([10; 32]), &[10; 32]);
    assert_fixed_shape(
        HubCardGovernanceBootstrapRequestNonce::from_bytes([11; 32]),
        &[11; 32],
    );
}

#[test]
fn fixed_byte_accessors_preserve_exact_bytes() {
    let value = PacketNonce::from_bytes([9; PacketNonce::BYTE_LEN]);
    assert_eq!(value.as_bytes(), &[9; 24]);
    assert_eq!(value.as_ref(), &[9; 24]);
    assert_eq!(value.into_bytes(), [9; 24]);
}

#[test]
fn raw_key_and_capability_ids_use_separate_domains() {
    let key = X25519PublicKey::from_bytes([0x55; 32]);
    let secret = CapabilitySecret::from_bytes([0x55; 32]);

    assert_ne!(
        derive_encryption_key_id(&key).into_bytes(),
        derive_capability_id(&secret).into_bytes()
    );
}

#[test]
fn content_type_accepts_ascii_boundary_with_exact_shape() {
    let text = "a".repeat(CONTENT_TYPE_ASCII_BYTES);
    let value = ContentType::new(text.clone()).unwrap();
    assert_eq!(value.len(), CONTENT_TYPE_ASCII_BYTES);
    assert!(!value.is_empty());
    assert_eq!(value.as_str(), text);

    let encoded = postcard::to_allocvec(&value).unwrap();
    assert_eq!(encoded.len(), CONTENT_TYPE_ASCII_BYTES + 1);
    assert_eq!(encoded[0], CONTENT_TYPE_ASCII_BYTES as u8);
    assert_eq!(
        postcard::from_bytes::<ContentType>(&encoded).unwrap(),
        value
    );
    assert_eq!(value.into_inner(), text);
}

#[test]
fn content_type_rejects_too_long_and_non_ascii_values() {
    assert_eq!(
        ContentType::new(String::new()),
        Err(ContentTypeError::Empty)
    );
    assert_eq!(
        ContentType::new("a".repeat(CONTENT_TYPE_ASCII_BYTES + 1)),
        Err(ContentTypeError::TooLong {
            actual: CONTENT_TYPE_ASCII_BYTES + 1,
            limit: CONTENT_TYPE_ASCII_BYTES,
        })
    );
    assert_eq!(
        ContentType::new("text/plain\u{e9}".to_owned()),
        Err(ContentTypeError::NonAscii { index: 10 })
    );

    let encoded_non_ascii = postcard::to_allocvec("\u{e9}").unwrap();
    assert!(postcard::from_bytes::<ContentType>(&encoded_non_ascii).is_err());

    let encoded_too_long =
        postcard::to_allocvec(&"a".repeat(CONTENT_TYPE_ASCII_BYTES + 1)).unwrap();
    assert!(postcard::from_bytes::<ContentType>(&encoded_too_long).is_err());
}

macro_rules! assert_registry {
    ($type:ty, [$($constant:expr => $code:literal),+ $(,)?]) => {{
        assert_registry!($type, [$($constant => $code),+], reserved []);
    }};
    (
        $type:ty,
        [$($constant:expr => $code:literal),+ $(,)?],
        reserved [$($reserved:literal),*]
    ) => {{
        $(
            assert_eq!($constant.code(), $code);
            assert_eq!(<$type>::from_code($code).unwrap(), $constant);
            let encoded = postcard::to_allocvec(&$constant).unwrap();
            assert_eq!(encoded, [$code]);
            assert_eq!(postcard::from_bytes::<$type>(&encoded).unwrap(), $constant);
            assert!(!<$type>::is_reserved($code));
        )+

        let error = <$type>::from_code(0).unwrap_err();
        assert_eq!(error.code(), 0);
        assert!(postcard::from_bytes::<$type>(&[0]).is_err());
        assert!(postcard::from_bytes::<$type>(&[127]).is_err());

        // A retired code is reserved: it never decodes, and no constant takes it again.
        let reserved: &[u16] = &[$($reserved),*];
        assert_eq!(<$type>::RESERVED, reserved);
        for &code in reserved {
            assert!(<$type>::is_reserved(code));
            assert_eq!(<$type>::from_code(code).unwrap_err().code(), code);
            let encoded = postcard::to_allocvec(&code).unwrap();
            assert!(postcard::from_bytes::<$type>(&encoded).is_err());
        }
    }};
}

#[test]
fn closed_u16_registries_accept_only_frozen_codes() {
    assert_registry!(SparseMerkleSiblingKind, [
        SparseMerkleSiblingKind::VALUE => 1,
        SparseMerkleSiblingKind::MERGE_WITH_ZERO => 2,
    ]);
    assert_registry!(ContactState, [
        ContactState::PENDING => 1,
        ContactState::IGNORED => 2,
        ContactState::ACCEPTED => 3,
        ContactState::BLOCKED => 4,
    ]);
    assert_registry!(DeviceOperationKind, [
        DeviceOperationKind::DOMAIN_OPERATION => 1,
    ], reserved [2]);
    assert_registry!(ScopeKind, [ScopeKind::ACCOUNT => 1]);
}

/// An open registry keeps its codes, decodes and re-encodes a code this build does not know as
/// unknown, and refuses only its retired codes.
macro_rules! assert_open_registry {
    ($type:ty, [$($constant:expr => $code:literal),+ $(,)?]) => {{
        assert_open_registry!($type, [$($constant => $code),+], reserved []);
    }};
    (
        $type:ty,
        [$($constant:expr => $code:literal),+ $(,)?],
        reserved [$($reserved:literal),*]
    ) => {{
        $(
            assert_eq!($constant.code(), $code);
            assert!($constant.is_known());
            assert_eq!(<$type>::from_code($code), Some($constant));
            let encoded = postcard::to_allocvec(&$constant).unwrap();
            assert_eq!(encoded, [$code]);
            assert_eq!(postcard::from_bytes::<$type>(&encoded).unwrap(), $constant);
            assert!(!<$type>::is_reserved($code));
        )+

        for code in [0_u8, 127] {
            let future = postcard::from_bytes::<$type>(&[code]).unwrap();
            assert!(!future.is_known());
            assert_eq!(future.code(), u16::from(code));
            assert_eq!(postcard::to_allocvec(&future).unwrap(), [code]);
        }

        let reserved: &[u16] = &[$($reserved),*];
        assert_eq!(<$type>::RESERVED, reserved);
        for &code in reserved {
            assert!(<$type>::is_reserved(code));
            assert!(<$type>::from_code(code).is_none());
            let encoded = postcard::to_allocvec(&code).unwrap();
            assert!(postcard::from_bytes::<$type>(&encoded).is_err());
        }
    }};
}

#[test]
fn open_u16_registries_keep_frozen_codes_and_decode_future_codes_as_unknown() {
    assert_open_registry!(RelationshipEventKind, [
        RelationshipEventKind::CONTACT_ACCEPTED => 2,
        RelationshipEventKind::REQUEST_WITHDRAWN => 3,
        RelationshipEventKind::CONTACT_REMOVED => 4,
    ], reserved [1]);
    assert_open_registry!(DocumentKind, [
        DocumentKind::ACCOUNT_CORE => 1,
        DocumentKind::NOTE => 2,
    ], reserved [3]);
    assert_open_registry!(PacketKind, [
        PacketKind::GENERIC => 1,
        PacketKind::FRIEND_DECISION => 3,
    ], reserved [2]);
    assert_open_registry!(PayloadClass, [
        PayloadClass::INLINE => 1,
        PayloadClass::CONTENT_REF => 2,
        PayloadClass::SESSION_CONTROL => 3,
    ]);
    assert_open_registry!(FriendDecisionKind, [
        FriendDecisionKind::ACCEPTED => 1,
        FriendDecisionKind::WITHDRAWN => 2,
        FriendDecisionKind::REMOVED => 3,
    ]);
    assert_open_registry!(HubCardGovernanceBootstrapPurpose, [
        HubCardGovernanceBootstrapPurpose::HUB_CARD_IMPORT => 1,
    ]);
    assert_open_registry!(DescriptorCarrierKind, [DescriptorCarrierKind::OPAQUE_DESCRIPTOR => 1]);
    assert_open_registry!(SpaceDirectoryLeftReason, [
        SpaceDirectoryLeftReason::LEFT => 1,
        SpaceDirectoryLeftReason::REMOVED => 2,
    ]);
    assert_open_registry!(SyncDocumentDescriptorKind, [
        SyncDocumentDescriptorKind::ACCOUNT => 1,
        SyncDocumentDescriptorKind::RELATIONSHIP => 2,
    ]);
    assert_open_registry!(ActivityDirection, [
        ActivityDirection::SENT => 1,
        ActivityDirection::RECEIVED => 2,
    ]);
    assert_open_registry!(PairingRecoveryPurpose, [
        PairingRecoveryPurpose::POST_AUTHORIZATION => 1,
    ]);
    assert_open_registry!(AudioScopeKind, [
        AudioScopeKind::DIRECT => 1,
    ], reserved [2]);
    assert_open_registry!(AudioRejectReason, [
        AudioRejectReason::DECLINED => 1,
        AudioRejectReason::BUSY => 2,
        AudioRejectReason::UNSUPPORTED => 3,
        AudioRejectReason::UNAUTHORIZED => 4,
        AudioRejectReason::EXPIRED => 5,
    ]);
    assert_open_registry!(AudioStopReason, [
        AudioStopReason::CANCELLED => 1,
        AudioStopReason::AUTHORITY_CHANGED => 2,
        AudioStopReason::EXPIRED => 3,
        AudioStopReason::PROTOCOL_ERROR => 4,
        AudioStopReason::DEVICE_LOST => 5,
    ]);
    assert_open_registry!(BackupBuddyRequestKind, [
        BackupBuddyRequestKind::MEET => 1,
        BackupBuddyRequestKind::OFFER => 2,
        BackupBuddyRequestKind::RETRIEVE => 3,
    ]);
    assert_open_registry!(BackupBuddyOutcome, [
        BackupBuddyOutcome::OK => 1,
        BackupBuddyOutcome::NOT_TRUSTED => 2,
        BackupBuddyOutcome::REFUSED => 3,
        BackupBuddyOutcome::NOT_HELD => 4,
    ]);
    assert_open_registry!(DeviceCatalogKind, [
        DeviceCatalogKind::REQUEST => 1,
        DeviceCatalogKind::PAGE => 2,
        DeviceCatalogKind::MANIFEST_AUTHORITY_PAGE => 3,
        DeviceCatalogKind::PROFILE_REVISIONS_PAGE => 4,
        DeviceCatalogKind::PROFILE_CARDS_PAGE => 5,
    ]);
    assert_open_registry!(PeerGovernanceKind, [
        PeerGovernanceKind::REQUEST => 1,
        PeerGovernanceKind::PAGE => 2,
        PeerGovernanceKind::MANIFEST_AUTHORITY_PAGE => 3,
    ]);
    assert_open_registry!(ManifestRefreshKind, [
        ManifestRefreshKind::REQUEST => 1,
        ManifestRefreshKind::PAGE => 2,
        ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_REQUEST => 3,
        ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_ANCHOR => 4,
        ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE => 5,
    ]);
    assert_open_registry!(DeviceSyncErrorCode, [
        DeviceSyncErrorCode::INVALID_OPEN => 1,
        DeviceSyncErrorCode::UNAUTHORIZED => 2,
        DeviceSyncErrorCode::LIMIT_EXCEEDED => 3,
        DeviceSyncErrorCode::PROTOCOL => 4,
        DeviceSyncErrorCode::CONFLICT => 5,
        DeviceSyncErrorCode::INTERNAL => 6,
        DeviceSyncErrorCode::BUSY => 7,
    ]);
    assert_open_registry!(PairingCarrierKind, [
        PairingCarrierKind::PRE_AUTHORIZATION => 1,
        PairingCarrierKind::CONFIRMATION => 2,
        PairingCarrierKind::COMPLETION => 3,
        PairingCarrierKind::AUTHORIZATION_REQUEST => 4,
        PairingCarrierKind::AUTHORIZATION_PROPOSAL => 5,
        PairingCarrierKind::BOOTSTRAP_ENVELOPE => 6,
        PairingCarrierKind::ACCOUNT_GOVERNANCE_REQUEST => 7,
        PairingCarrierKind::ACCOUNT_GOVERNANCE_PAGE => 8,
        PairingCarrierKind::BOOTSTRAP_CONFIRMATION => 9,
        PairingCarrierKind::RECOVERY_REQUEST => 10,
        PairingCarrierKind::RECOVERY_BOOTSTRAP => 11,
        PairingCarrierKind::RECOVERY_INSTALLED => 12,
        PairingCarrierKind::MANIFEST_AUTHORITY_PAGE => 13,
    ]);
    assert_open_registry!(PairingMode, [PairingMode::QR => 1]);
}

#[test]
fn governance_registry_preserves_future_codes_and_rejects_retired_codes() {
    for (kind, code) in [
        (GovernanceActionKind::AUTHORIZE, 1_u16),
        (GovernanceActionKind::REVOKE_WITH_LANES, 3),
        (GovernanceActionKind::DEVICE_ACTIVATED, 4),
    ] {
        assert_eq!(kind.code(), code);
        assert_eq!(GovernanceActionKind::from_code(code), Some(kind));
        assert_eq!(postcard::to_allocvec(&kind).unwrap(), vec![code as u8]);
        assert_eq!(
            postcard::from_bytes::<GovernanceActionKind>(&[code as u8]).unwrap(),
            kind
        );
    }
    assert!(GovernanceActionKind::from_code(2).is_none());
    assert!(postcard::from_bytes::<GovernanceActionKind>(&[2]).is_err());
    assert_eq!(GovernanceActionKind::RESERVED, &[2]);
    assert!(GovernanceActionKind::is_reserved(2));
    for code in [0_u8, 127] {
        let future = postcard::from_bytes::<GovernanceActionKind>(&[code]).unwrap();
        assert!(!future.is_known());
        assert_eq!(future.code(), u16::from(code));
        assert_eq!(postcard::to_allocvec(&future).unwrap(), vec![code]);
    }
}

#[test]
fn device_sync_registries_keep_existing_codes_and_preserve_future_values() {
    for (kind, code) in [
        (DeviceSyncRecordKind::SYNC_OPEN, 1_u8),
        (DeviceSyncRecordKind::AUTOMERGE_MESSAGE, 2),
        (DeviceSyncRecordKind::SESSION_CLOSE, 3),
        (DeviceSyncRecordKind::SESSION_ERROR, 4),
        (DeviceSyncRecordKind::MAILBOX_STATE, 5),
        (DeviceSyncRecordKind::SLOT_PROPOSALS, 6),
    ] {
        assert_eq!(kind.code(), u16::from(code));
        assert_eq!(DeviceSyncRecordKind::from_code(u16::from(code)), Some(kind));
        assert_eq!(postcard::to_allocvec(&kind).unwrap(), vec![code]);
        assert_eq!(
            postcard::from_bytes::<DeviceSyncRecordKind>(&[code]).unwrap(),
            kind
        );
    }
    assert_eq!(DeviceSyncCarrierKind::OPAQUE_PAYLOAD.code(), 1);
    assert_eq!(
        postcard::to_allocvec(&DeviceSyncCarrierKind::OPAQUE_PAYLOAD).unwrap(),
        vec![1]
    );
    for code in [0_u8, 127] {
        let record = postcard::from_bytes::<DeviceSyncRecordKind>(&[code]).unwrap();
        let carrier = postcard::from_bytes::<DeviceSyncCarrierKind>(&[code]).unwrap();
        assert!(!record.is_known());
        assert!(!carrier.is_known());
        assert_eq!(postcard::to_allocvec(&record).unwrap(), vec![code]);
        assert_eq!(postcard::to_allocvec(&carrier).unwrap(), vec![code]);
    }
}

#[test]
fn private_relationship_policy_registry_is_open_and_preserves_existing_codes() {
    // CF1 opens this registry so a future policy stays a readable source-chain link.
    for (kind, code) in [
        (PrivateRelationshipPolicyCode::IGNORE, 1),
        (PrivateRelationshipPolicyCode::BLOCK, 2),
        (PrivateRelationshipPolicyCode::UNBLOCK, 3),
        (PrivateRelationshipPolicyCode::EXPIRE, 4),
        (PrivateRelationshipPolicyCode::LANE_OVERFLOW, 5),
        (PrivateRelationshipPolicyCode::SELECTOR_OVERFLOW, 6),
        (PrivateRelationshipPolicyCode::RETIRE, 7),
    ] {
        assert_eq!(kind.code(), code);
        assert!(kind.is_known());
        let bytes = postcard::to_allocvec(&kind).unwrap();
        assert_eq!(bytes, [code as u8]);
        assert_eq!(
            postcard::from_bytes::<PrivateRelationshipPolicyCode>(&bytes).unwrap(),
            kind
        );
    }
    for code in [0_u8, 99, 127] {
        let kind: PrivateRelationshipPolicyCode = postcard::from_bytes(&[code]).unwrap();
        assert_eq!(kind.code(), u16::from(code));
        assert!(!kind.is_known());
        assert_eq!(postcard::to_allocvec(&kind).unwrap(), [code]);
    }
}

#[test]
fn receipt_status_registry_is_open_and_preserves_received() {
    // R-FRIEND-6 opens this registry: a status a newer build adds decodes and settles nothing.
    for (status, code) in [
        (ReceiptStatus::RECEIVED, 1),
        (ReceiptStatus::RETRY_LATER, 2),
    ] {
        assert_eq!(status.code(), code);
        assert!(status.is_known());
        let bytes = postcard::to_allocvec(&status).unwrap();
        assert_eq!(bytes, [code as u8]);
        assert_eq!(
            postcard::from_bytes::<ReceiptStatus>(&bytes).unwrap(),
            status
        );
    }
    for code in [0_u8, 3, 127] {
        let status: ReceiptStatus = postcard::from_bytes(&[code]).unwrap();
        assert_eq!(status.code(), u16::from(code));
        assert!(!status.is_known());
        assert_eq!(postcard::to_allocvec(&status).unwrap(), [code]);
    }
}

#[test]
fn hpke_suite_has_exact_shape_and_decodes_any_substitution_as_unknown() {
    let suite = KeyWrapSuite::new();
    assert_eq!(suite.kem_id(), 0x0020);
    assert_eq!(suite.kdf_id(), 0x0001);
    assert_eq!(suite.aead_id(), 0x0003);
    assert_eq!(suite.unknown_id(), None);

    let encoded = postcard::to_allocvec(&suite).unwrap();
    assert_eq!(encoded, [0x20, 0x01, 0x03]);
    assert_eq!(
        postcard::from_bytes::<KeyWrapSuite>(&encoded).unwrap(),
        suite
    );

    for (bytes, unknown) in [
        ([0x21, 0x01, 0x03], 0x21),
        ([0x20, 0x02, 0x03], 0x02),
        ([0x20, 0x01, 0x04], 0x04),
    ] {
        let future = postcard::from_bytes::<KeyWrapSuite>(&bytes).unwrap();
        assert_eq!(future.unknown_id(), Some(unknown));
        assert_eq!(postcard::to_allocvec(&future).unwrap(), bytes);
    }
    assert!(postcard::from_bytes::<KeyWrapSuite>(&[0x20, 0x01]).is_err());
}
