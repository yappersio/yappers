use hub_core::{
    bounded::BoundedBytes,
    governance::{
        DocumentIdBodyV1, OperationIdBodyV1, ScopeIdBodyV1, SignedOpUnsignedV1, derive_document_id,
        derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, ManifestId},
    wire::{DeviceOperationKindV1, DocumentKindV1, WireVersionV1},
};
use hub_crypto::{CryptoError, DeviceKeyBundle, EntropyError, EntropySource};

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
fn matching_bundle_proves_local_authorship() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let device = DeviceKeyBundle::generate(3, &mut entropy).unwrap();
    let operation = signed_operation(&device, [9; 32]);

    let local = device.prove_locally_authored(&operation).unwrap();
    assert_eq!(local.operation(), &operation);
    assert_eq!(local.into_operation(), operation);
}

#[test]
fn foreign_bundle_cannot_prove_replayed_operation() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let author = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let other = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let foreign_operation = signed_operation(&author, [10; 32]);

    assert_eq!(
        other
            .prove_locally_authored(&foreign_operation)
            .unwrap_err(),
        CryptoError::SigningIdentityMismatch
    );
}

#[test]
fn tampered_operation_cannot_prove_local_authorship() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let mut operation = signed_operation(&device, [11; 32]);
    let mut signature = operation.device_signature.into_bytes();
    signature[0] ^= 1;
    operation.device_signature = hub_core::wire::Ed25519SignatureV1::from_bytes(signature);

    assert_eq!(
        device.prove_locally_authored(&operation).unwrap_err(),
        CryptoError::InvalidSignature
    );

    let mut invalid_body = signed_operation(&device, [12; 32]);
    invalid_body.unsigned.id_body.created_at_ms += 1;
    assert_eq!(
        device.prove_locally_authored(&invalid_body).unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
}

#[test]
fn local_authorship_debug_exposes_no_device_secret() {
    let mut entropy = PatternEntropy {
        call: 0,
        fail_on_call: None,
    };
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let operation = signed_operation(&device, [13; 32]);
    let local = device.prove_locally_authored(&operation).unwrap();
    let debug = format!("{local:?}");

    assert!(debug.contains("LocallyAuthoredSourceOperation"));
    assert!(debug.contains("operation"));
    assert!(!debug.contains("[2, 2, 2"));
    assert!(!debug.contains("[3, 3, 3"));
    assert!(!debug.contains("secret"));
}

fn signed_operation(
    device: &DeviceKeyBundle,
    account_bytes: [u8; 32],
) -> hub_core::governance::SignedOpV1 {
    let account_id = AccountId::from_bytes(account_bytes);
    let scope_body = ScopeIdBodyV1::account(account_id);
    let scope_id = derive_scope_id(&scope_body).unwrap();
    let document_body = DocumentIdBodyV1 {
        version: WireVersionV1::new(),
        scope_id,
        document_kind: DocumentKindV1::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let document_id = derive_document_id(&document_body).unwrap();
    let id_body = OperationIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        scope_id,
        document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: ManifestId::from_bytes([7; 32]),
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1_000,
        carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1, 2, 3]).unwrap(),
    };
    device
        .sign_operation(SignedOpUnsignedV1 {
            version: WireVersionV1::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}
