#![allow(dead_code)]

use hub_core::{
    bounded::BoundedBytes,
    governance::{OperationIdBodyV1, SignedOpUnsignedV1, derive_operation_id},
    ids::{AccountId, DocumentId, ManifestId, OperationId, ScopeId},
    wire::{DeviceOperationKindV1, WireVersionV1},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, LocallyAuthoredSourceOperation};
use hub_store::SourceSelector;

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

pub(crate) struct LocalSourceAuthor {
    keys: DeviceKeyBundle,
    account_id: AccountId,
}

impl LocalSourceAuthor {
    pub(crate) fn new(seed: u8) -> Self {
        Self {
            keys: DeviceKeyBundle::generate(1, &mut PatternEntropy(seed)).expect("device keys"),
            account_id: AccountId::from_bytes([1; 32]),
        }
    }

    pub(crate) fn with_account(seed: u8, account_id: AccountId) -> Self {
        Self {
            keys: DeviceKeyBundle::generate(1, &mut PatternEntropy(seed)).expect("device keys"),
            account_id,
        }
    }

    pub(crate) fn selector(&self) -> SourceSelector {
        SourceSelector {
            account_id: self.account_id,
            device_id: self.keys.device_id(),
            device_generation: self.keys.generation(),
        }
    }

    pub(crate) fn account_id(&self) -> AccountId {
        self.account_id
    }

    pub(crate) fn operation(
        &self,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        marker: u8,
    ) -> LocallyAuthoredSourceOperation {
        self.operation_with_payload(source_seq, previous_operation_id, marker, 1)
    }

    pub(crate) fn operation_with_payload(
        &self,
        source_seq: u64,
        previous_operation_id: Option<OperationId>,
        marker: u8,
        payload_bytes: usize,
    ) -> LocallyAuthoredSourceOperation {
        let id_body = OperationIdBodyV1 {
            version: WireVersionV1::new(),
            account_id: self.account_id,
            scope_id: ScopeId::from_bytes([2; 32]),
            document_id: DocumentId::from_bytes([3; 32]),
            author_device_id: self.keys.device_id(),
            author_device_generation: self.keys.generation(),
            author_manifest_id: ManifestId::from_bytes([5; 32]),
            source_seq,
            previous_operation_id,
            created_at_ms: 1_000 + u64::from(marker),
            carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
            schema_version: 1,
            payload: BoundedBytes::new(vec![marker; payload_bytes]).expect("payload"),
        };
        let signed = self
            .keys
            .sign_operation(SignedOpUnsignedV1 {
                version: WireVersionV1::new(),
                operation_id: derive_operation_id(&id_body).expect("operation id"),
                id_body,
            })
            .expect("signed operation");
        self.keys
            .prove_locally_authored(&signed)
            .expect("local authorship proof")
    }
}
