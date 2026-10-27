//! Persisted governance distinguishes supported signatures, future semantics and damaged bytes.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::{codec::UnknownPart, governance::GovernanceRefs, ids::DeviceId};
use hub_crypto::{AccountMnemonic, RootSigningKey};

fn fixture() -> (RootSigningKey, GovernanceEnvelope) {
    let root = AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about")
        .unwrap().derive_root_signing_key().unwrap();
    let operation = root
        .revoke_device(
            DeviceId::from_bytes([2; 32]),
            1,
            0,
            None,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    (root, operation)
}

#[test]
fn supported_even_fields_keep_exact_root_signature_and_stored_bytes() {
    let (root, operation) = fixture();
    let mut unsigned = operation.unsigned;
    unsigned.id_body.ext = postcard::from_bytes(&[3, 2, 1, 0xa5]).unwrap();
    unsigned.governance_op_id =
        hub_core::governance::derive_governance_op_id(&unsigned.id_body).unwrap();
    let operation = root.sign_governance(unsigned).unwrap();
    let encoded = encode_operation(&encode_canonical_body(&operation).unwrap()).unwrap();
    let decoded = decode_operation(
        &encoded,
        root.account_id(),
        operation.unsigned.governance_op_id,
    )
    .unwrap();
    assert_eq!(decoded, operation);
    assert_eq!(
        encode_operation(&encode_canonical_body(&decoded).unwrap()).unwrap(),
        encoded
    );
}

#[test]
fn future_critical_governance_remains_unknown_and_exact_on_disk() {
    let (root, mut operation) = fixture();
    operation.unsigned.id_body.ext = postcard::from_bytes(&[3, 3, 1, 0xa5]).unwrap();
    let encoded = encode_operation(&postcard::to_allocvec(&operation).unwrap()).unwrap();
    let operation_id = operation.unsigned.governance_op_id;
    assert!(matches!(
        decode_operation(&encoded, root.account_id(), operation_id),
        Err(GovernanceStoreError::Canonical(
            CanonicalWireError::Unknown(UnknownPart::CriticalField(3))
        ))
    ));
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let key = operation_key(root.account_id(), operation_id);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::GOVERNANCE)
        .unwrap()
        .insert(key.as_slice(), encoded.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.governance().get(root.account_id(), operation_id),
        Err(GovernanceStoreError::Canonical(
            CanonicalWireError::Unknown(_)
        ))
    ));
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::GOVERNANCE)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        encoded
    );
}

#[test]
fn damaged_understood_governance_is_still_corruption() {
    let (root, mut operation) = fixture();
    operation.unsigned.governance_op_id = GovernanceOpId::from_bytes([19; 32]);
    let encoded = encode_operation(&postcard::to_allocvec(&operation).unwrap()).unwrap();
    assert!(matches!(
        decode_operation(
            &encoded,
            root.account_id(),
            operation.unsigned.governance_op_id
        ),
        Err(GovernanceStoreError::Corrupt(_))
    ));
}
