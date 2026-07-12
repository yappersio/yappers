use hub_core::{
    limits::CONTENT_TYPE_ASCII_BYTES,
    wire::{
        CapabilitySecretV1, ContactStateV2, ContentTypeError, ContentTypeV1,
        DescriptorCarrierKindV1, DeviceCatalogKindV2, DeviceOperationKindV1,
        DeviceSyncCarrierKindV1, DeviceSyncCarrierKindV2, DeviceSyncErrorCodeV1,
        DeviceSyncRecordKindV1, DeviceSyncRecordKindV2, DocumentKindV1, Ed25519PublicKeyV1,
        Ed25519SignatureV1, FriendDecisionKindV1, FriendSubmissionSecretV1, GovernanceActionKindV1,
        HpkeEncapsulationV1, KeyWrapSuiteV1, MailboxBlockActionV1, MailboxCommandCarrierKindV1,
        MailboxItemKindV1, MailboxOperationV1, MailboxOutcomeV1, MailboxPayloadHashV1,
        MailboxRecordRoleV1, PacketKindV1, PacketNonceV1, PairingCarrierKindV1, PayloadClassV1,
        PeerGovernanceKindV2, PrivateRelationshipPolicyKindV2, ReceiptStatusV1,
        RelationshipEventKindV1, ScopeKindV1, SparseMerkleRootV1, SparseMerkleSiblingKindV1,
        WireVersionV1, WrappedKeyCiphertextV1, X25519PublicKeyV1, derive_capability_id,
        derive_encryption_key_id,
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
    assert_fixed_shape(Ed25519PublicKeyV1::from_bytes([1; 32]), &[1; 32]);
    assert_fixed_shape(Ed25519SignatureV1::from_bytes([2; 64]), &[2; 64]);
    assert_fixed_shape(X25519PublicKeyV1::from_bytes([3; 32]), &[3; 32]);
    assert_fixed_shape(PacketNonceV1::from_bytes([4; 24]), &[4; 24]);
    assert_fixed_shape(HpkeEncapsulationV1::from_bytes([5; 32]), &[5; 32]);
    assert_fixed_shape(WrappedKeyCiphertextV1::from_bytes([6; 48]), &[6; 48]);
    assert_fixed_shape(FriendSubmissionSecretV1::from_bytes([7; 16]), &[7; 16]);
    assert_fixed_shape(SparseMerkleRootV1::from_bytes([8; 32]), &[8; 32]);
    assert_fixed_shape(MailboxPayloadHashV1::from_bytes([9; 32]), &[9; 32]);
}

#[test]
fn fixed_byte_accessors_preserve_exact_bytes() {
    let value = PacketNonceV1::from_bytes([9; PacketNonceV1::BYTE_LEN]);
    assert_eq!(value.as_bytes(), &[9; 24]);
    assert_eq!(value.as_ref(), &[9; 24]);
    assert_eq!(value.into_bytes(), [9; 24]);
}

#[test]
fn raw_key_and_capability_ids_use_separate_domains() {
    let key = X25519PublicKeyV1::from_bytes([0x55; 32]);
    let secret = CapabilitySecretV1::from_bytes([0x55; 32]);

    assert_ne!(
        derive_encryption_key_id(&key).into_bytes(),
        derive_capability_id(&secret).into_bytes()
    );
}

#[test]
fn wire_version_is_exact_and_rejects_other_codes() {
    assert_eq!(WireVersionV1::new().code(), 1);
    assert_eq!(postcard::to_allocvec(&WireVersionV1::new()).unwrap(), [1]);
    assert_eq!(
        postcard::from_bytes::<WireVersionV1>(&[1]).unwrap(),
        WireVersionV1::new()
    );
    assert!(postcard::from_bytes::<WireVersionV1>(&[2]).is_err());
}

#[test]
fn content_type_accepts_ascii_boundary_with_exact_shape() {
    let text = "a".repeat(CONTENT_TYPE_ASCII_BYTES);
    let value = ContentTypeV1::new(text.clone()).unwrap();
    assert_eq!(value.len(), CONTENT_TYPE_ASCII_BYTES);
    assert!(!value.is_empty());
    assert_eq!(value.as_str(), text);

    let encoded = postcard::to_allocvec(&value).unwrap();
    assert_eq!(encoded.len(), CONTENT_TYPE_ASCII_BYTES + 1);
    assert_eq!(encoded[0], CONTENT_TYPE_ASCII_BYTES as u8);
    assert_eq!(
        postcard::from_bytes::<ContentTypeV1>(&encoded).unwrap(),
        value
    );
    assert_eq!(value.into_inner(), text);
}

#[test]
fn content_type_rejects_too_long_and_non_ascii_values() {
    assert_eq!(
        ContentTypeV1::new(String::new()),
        Err(ContentTypeError::Empty)
    );
    assert_eq!(
        ContentTypeV1::new("a".repeat(CONTENT_TYPE_ASCII_BYTES + 1)),
        Err(ContentTypeError::TooLong {
            actual: CONTENT_TYPE_ASCII_BYTES + 1,
            limit: CONTENT_TYPE_ASCII_BYTES,
        })
    );
    assert_eq!(
        ContentTypeV1::new("text/plain\u{e9}".to_owned()),
        Err(ContentTypeError::NonAscii { index: 10 })
    );

    let encoded_non_ascii = postcard::to_allocvec("\u{e9}").unwrap();
    assert!(postcard::from_bytes::<ContentTypeV1>(&encoded_non_ascii).is_err());

    let encoded_too_long =
        postcard::to_allocvec(&"a".repeat(CONTENT_TYPE_ASCII_BYTES + 1)).unwrap();
    assert!(postcard::from_bytes::<ContentTypeV1>(&encoded_too_long).is_err());
}

macro_rules! assert_registry {
    ($type:ty, [$($constant:expr => $code:literal),+ $(,)?]) => {{
        $(
            assert_eq!($constant.code(), $code);
            assert_eq!(<$type>::from_code($code).unwrap(), $constant);
            let encoded = postcard::to_allocvec(&$constant).unwrap();
            assert_eq!(encoded, [$code]);
            assert_eq!(postcard::from_bytes::<$type>(&encoded).unwrap(), $constant);
        )+

        let error = <$type>::from_code(0).unwrap_err();
        assert_eq!(error.code(), 0);
        assert!(postcard::from_bytes::<$type>(&[0]).is_err());
        assert!(postcard::from_bytes::<$type>(&[127]).is_err());
    }};
}

#[test]
fn closed_u16_registries_accept_only_frozen_codes() {
    assert_registry!(GovernanceActionKindV1, [
        GovernanceActionKindV1::AUTHORIZE => 1,
        GovernanceActionKindV1::REVOKE => 2,
        GovernanceActionKindV1::REVOKE_WITH_LANES => 3,
    ]);
    assert_registry!(RelationshipEventKindV1, [
        RelationshipEventKindV1::CONTACT_REQUESTED => 1,
        RelationshipEventKindV1::CONTACT_ACCEPTED => 2,
        RelationshipEventKindV1::REQUEST_WITHDRAWN => 3,
        RelationshipEventKindV1::CONTACT_REMOVED => 4,
    ]);
    assert_registry!(SparseMerkleSiblingKindV1, [
        SparseMerkleSiblingKindV1::VALUE => 1,
        SparseMerkleSiblingKindV1::MERGE_WITH_ZERO => 2,
    ]);
    assert_registry!(PrivateRelationshipPolicyKindV2, [
        PrivateRelationshipPolicyKindV2::IGNORE => 1,
        PrivateRelationshipPolicyKindV2::BLOCK => 2,
        PrivateRelationshipPolicyKindV2::UNBLOCK => 3,
        PrivateRelationshipPolicyKindV2::EXPIRE => 4,
        PrivateRelationshipPolicyKindV2::LANE_OVERFLOW => 5,
        PrivateRelationshipPolicyKindV2::SELECTOR_OVERFLOW => 6,
    ]);
    assert_registry!(ContactStateV2, [
        ContactStateV2::PENDING => 1,
        ContactStateV2::IGNORED => 2,
        ContactStateV2::ACCEPTED => 3,
        ContactStateV2::BLOCKED => 4,
    ]);
    assert_registry!(DeviceOperationKindV1, [
        DeviceOperationKindV1::DOMAIN_OPERATION => 1,
    ]);
    assert_registry!(ScopeKindV1, [ScopeKindV1::ACCOUNT => 1]);
    assert_registry!(DocumentKindV1, [
        DocumentKindV1::ACCOUNT_CORE => 1,
        DocumentKindV1::NOTE => 2,
        DocumentKindV1::ACTIVITY => 3,
    ]);
    assert_registry!(PacketKindV1, [
        PacketKindV1::GENERIC => 1,
        PacketKindV1::FRIEND_REQUEST => 2,
        PacketKindV1::FRIEND_DECISION => 3,
    ]);
    assert_registry!(PayloadClassV1, [
        PayloadClassV1::INLINE => 1,
        PayloadClassV1::CONTENT_REF => 2,
        PayloadClassV1::SESSION_CONTROL => 3,
    ]);
    assert_registry!(ReceiptStatusV1, [ReceiptStatusV1::RECEIVED => 1]);
    assert_registry!(FriendDecisionKindV1, [
        FriendDecisionKindV1::ACCEPTED => 1,
        FriendDecisionKindV1::WITHDRAWN => 2,
        FriendDecisionKindV1::REMOVED => 3,
        FriendDecisionKindV1::UNBLOCKED => 4,
    ]);
    assert_registry!(DeviceSyncCarrierKindV1, [DeviceSyncCarrierKindV1::OPAQUE_PAYLOAD => 1]);
    assert_registry!(DeviceSyncRecordKindV1, [
        DeviceSyncRecordKindV1::SYNC_OPEN => 1,
        DeviceSyncRecordKindV1::AUTOMERGE_MESSAGE => 2,
        DeviceSyncRecordKindV1::SESSION_CLOSE => 3,
        DeviceSyncRecordKindV1::SESSION_ERROR => 4,
    ]);
    assert_registry!(DeviceSyncCarrierKindV2, [DeviceSyncCarrierKindV2::OPAQUE_PAYLOAD => 1]);
    assert_registry!(DeviceSyncRecordKindV2, [
        DeviceSyncRecordKindV2::SYNC_OPEN => 1,
        DeviceSyncRecordKindV2::AUTOMERGE_MESSAGE => 2,
        DeviceSyncRecordKindV2::SESSION_CLOSE => 3,
        DeviceSyncRecordKindV2::SESSION_ERROR => 4,
    ]);
    assert_registry!(DeviceCatalogKindV2, [
        DeviceCatalogKindV2::REQUEST => 1,
        DeviceCatalogKindV2::PAGE => 2,
    ]);
    assert_registry!(PeerGovernanceKindV2, [
        PeerGovernanceKindV2::REQUEST => 1,
        PeerGovernanceKindV2::PAGE => 2,
    ]);
    assert_registry!(DeviceSyncErrorCodeV1, [
        DeviceSyncErrorCodeV1::INVALID_OPEN => 1,
        DeviceSyncErrorCodeV1::UNAUTHORIZED => 2,
        DeviceSyncErrorCodeV1::LIMIT_EXCEEDED => 3,
        DeviceSyncErrorCodeV1::PROTOCOL => 4,
        DeviceSyncErrorCodeV1::CONFLICT => 5,
        DeviceSyncErrorCodeV1::INTERNAL => 6,
    ]);
    assert_registry!(PairingCarrierKindV1, [PairingCarrierKindV1::OPAQUE_PAYLOAD => 1]);
    assert_registry!(MailboxCommandCarrierKindV1, [MailboxCommandCarrierKindV1::OPAQUE_PAYLOAD => 1]);
    assert_registry!(MailboxRecordRoleV1, [
        MailboxRecordRoleV1::REQUEST => 1,
        MailboxRecordRoleV1::RESPONSE => 2,
        MailboxRecordRoleV1::ITEM => 3,
        MailboxRecordRoleV1::COMPLETE => 4,
    ]);
    assert_registry!(MailboxOperationV1, [
        MailboxOperationV1::RESOLVE => 1,
        MailboxOperationV1::RESOLVER_UPDATE => 2,
        MailboxOperationV1::SUBMIT => 3,
        MailboxOperationV1::FETCH => 4,
        MailboxOperationV1::LEASE_ACK => 5,
        MailboxOperationV1::BLOCK => 6,
        MailboxOperationV1::REFRESH => 7,
        MailboxOperationV1::DELETE => 8,
    ]);
    assert_registry!(MailboxItemKindV1, [
        MailboxItemKindV1::PACKET => 1,
        MailboxItemKindV1::RECEIPT => 2,
    ]);
    assert_registry!(MailboxOutcomeV1, [
        MailboxOutcomeV1::ACCEPTED => 1,
        MailboxOutcomeV1::FOUND => 2,
        MailboxOutcomeV1::NOT_FOUND => 3,
        MailboxOutcomeV1::RETRY_LATER => 4,
        MailboxOutcomeV1::REJECTED => 5,
    ]);
    assert_registry!(MailboxBlockActionV1, [
        MailboxBlockActionV1::BLOCK => 1,
        MailboxBlockActionV1::UNBLOCK => 2,
    ]);
    assert_registry!(DescriptorCarrierKindV1, [DescriptorCarrierKindV1::OPAQUE_DESCRIPTOR => 1]);
}

#[test]
fn hpke_suite_has_exact_shape_and_rejects_any_substitution() {
    let suite = KeyWrapSuiteV1::new();
    assert_eq!(suite.kem_id(), 0x0020);
    assert_eq!(suite.kdf_id(), 0x0001);
    assert_eq!(suite.aead_id(), 0x0003);

    let encoded = postcard::to_allocvec(&suite).unwrap();
    assert_eq!(encoded, [0x20, 0x01, 0x03]);
    assert_eq!(
        postcard::from_bytes::<KeyWrapSuiteV1>(&encoded).unwrap(),
        suite
    );

    assert!(postcard::from_bytes::<KeyWrapSuiteV1>(&[0x21, 0x01, 0x03]).is_err());
    assert!(postcard::from_bytes::<KeyWrapSuiteV1>(&[0x20, 0x02, 0x03]).is_err());
    assert!(postcard::from_bytes::<KeyWrapSuiteV1>(&[0x20, 0x01, 0x04]).is_err());
}
