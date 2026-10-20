use hub_core::{
    bounded::BoundedBytes,
    governance::{
        DocumentIdBody, OperationIdBody, ScopeIdBody, SignedOpUnsigned, derive_document_id,
        derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, ManifestId},
    wire::{DeviceOperationKind, DocumentKind, WireVersion},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, verify_device_operation,
};

struct PatternEntropy {
    call: u8,
    fail_on_call: Option<u8>,
}

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.call += 1;
        if self.fail_on_call == Some(self.call) {
            return Err(EntropyError::Unavailable);
        }
        destination.fill(self.call);
        Ok(())
    }
}

#[test]
fn device_material_is_independent_and_deterministic_under_injected_entropy() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let keys = DeviceKeyBundle::generate(7, &mut entropy).unwrap();

    assert_eq!(keys.generation(), 7);
    assert_eq!(keys.device_id().as_bytes(), &[1_u8; 32]);
    assert_ne!(
        keys.signing_key().public_key().as_bytes(),
        keys.encryption_key().public_key().as_bytes()
    );
    assert_eq!(
        keys.encryption_key().key_id(),
        hub_core::wire::derive_encryption_key_id(&keys.encryption_key().public_key())
    );
}

#[test]
fn invalid_generation_consumes_no_entropy() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    assert_eq!(
        DeviceKeyBundle::generate(0, &mut entropy).unwrap_err(),
        CryptoError::InvalidDeviceGeneration
    );
    assert_eq!(entropy.call, 0);
}

#[test]
fn every_entropy_failure_point_propagates() {
    for fail_on_call in 1..=3 {
        let mut entropy = PatternEntropy {
            call: 0,
            fail_on_call: Some(fail_on_call),
        };
        assert_eq!(
            DeviceKeyBundle::generate(1, &mut entropy).unwrap_err(),
            CryptoError::EntropyUnavailable
        );
    }
}

#[test]
fn device_debug_does_not_expose_injected_secret_patterns() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let keys = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let debug = format!("{keys:?}");

    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("[2, 2, 2"));
    assert!(!debug.contains("[3, 3, 3"));
}

#[test]
fn matching_bundle_verifies_its_signed_operation() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let device = DeviceKeyBundle::generate(3, &mut entropy).unwrap();
    let operation = signed_operation(&device, [9; 32]);

    assert_eq!(
        verify_device_operation(device.signing_key().public_key(), &operation),
        Ok(())
    );
    assert_eq!(
        operation.unsigned.id_body.author_device_id,
        device.device_id()
    );
}

#[test]
fn foreign_key_cannot_verify_replayed_operation() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let author = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let other = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let foreign_operation = signed_operation(&author, [10; 32]);

    assert_eq!(
        verify_device_operation(other.signing_key().public_key(), &foreign_operation).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn tampered_operation_fails_existing_signature_verification() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let mut operation = signed_operation(&device, [11; 32]);
    let mut signature = operation.device_signature.into_bytes();
    signature[0] ^= 1;
    operation.device_signature = hub_core::wire::Ed25519Signature::from_bytes(signature);

    assert_eq!(
        verify_device_operation(device.signing_key().public_key(), &operation).unwrap_err(),
        CryptoError::InvalidSignature
    );

    let mut invalid_body = signed_operation(&device, [12; 32]);
    invalid_body.unsigned.id_body.created_at_ms += 1;
    assert_eq!(
        verify_device_operation(device.signing_key().public_key(), &invalid_body).unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
}

#[test]
fn signed_operation_debug_exposes_no_device_secret() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let operation = signed_operation(&device, [13; 32]);
    let debug = format!("{operation:?}");

    assert!(debug.contains("SignedOp"));
    assert!(debug.contains("operation"));
    assert!(!debug.contains("[2, 2, 2"));
    assert!(!debug.contains("[3, 3, 3"));
    assert!(!debug.contains("secret"));
}

fn signed_operation(
    device: &DeviceKeyBundle,
    account_bytes: [u8; 32],
) -> hub_core::governance::SignedOp {
    let account_id = AccountId::from_bytes(account_bytes);
    let scope_body = ScopeIdBody::account(account_id);
    let scope_id = derive_scope_id(&scope_body).unwrap();
    let document_body = DocumentIdBody {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let document_id = derive_document_id(&document_body).unwrap();
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        scope_id,
        document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: ManifestId::from_bytes([7; 32]),
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1_000,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1, 2, 3]).unwrap(),
    };
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}
