//! Explicit V1 durable-delivery receipt wire body.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBodyV1, CanonicalShapeError, WireBodyV1, private},
    ids::{AccountId, DeliveryId, DeviceId, ManifestId, PacketId},
    limits::RECEIPT_BODY_BYTES,
    message::MessageType,
    wire::{Ed25519SignatureV1, ReceiptStatusV1, WireVersionV1},
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptUnsignedV1 {
    pub version: WireVersionV1,
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub packet_id: PacketId,
    pub sender_account: AccountId,
    pub receiver_account: AccountId,
    pub receiving_device: DeviceId,
    pub receiving_device_generation: u32,
    pub recipient_manifest_id: ManifestId,
    pub receipt_seq: u64,
    pub status: ReceiptStatusV1,
    pub received_at_ms: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptV1 {
    pub version: WireVersionV1,
    pub unsigned: ReceiptUnsignedV1,
    pub device_signature: Ed25519SignatureV1,
}

impl std::fmt::Debug for ReceiptUnsignedV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ReceiptUnsignedV1")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ReceiptV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ReceiptV1")
            .field("status", &self.unsigned.status)
            .finish_non_exhaustive()
    }
}

impl ReceiptUnsignedV1 {
    pub fn validate_shape(&self) -> Result<(), ReceiptShapeError> {
        if self.receiving_device_generation == 0 {
            return Err(ReceiptShapeError::ZeroReceivingDeviceGeneration);
        }
        if self.receipt_seq == 0 {
            return Err(ReceiptShapeError::ZeroReceiptSequence);
        }
        Ok(())
    }
}

impl ReceiptV1 {
    pub fn validate_shape(&self) -> Result<(), ReceiptShapeError> {
        self.unsigned.validate_shape()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReceiptShapeError {
    #[error("receiving device generation must be at least one")]
    ZeroReceivingDeviceGeneration,
    #[error("receipt sequence must be at least one")]
    ZeroReceiptSequence,
}

impl private::Sealed for ReceiptUnsignedV1 {}

impl CanonicalBodyV1 for ReceiptUnsignedV1 {
    const BODY_NAME: &'static str = "receipt-unsigned-v1";
    const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        ReceiptUnsignedV1::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid receipt-unsigned-v1"))
    }
}

impl private::Sealed for ReceiptV1 {}

impl CanonicalBodyV1 for ReceiptV1 {
    const BODY_NAME: &'static str = "receipt-v1";
    const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        ReceiptV1::validate_shape(self).map_err(|_| CanonicalShapeError::new("invalid receipt-v1"))
    }
}

impl WireBodyV1 for ReceiptV1 {
    const MESSAGE_TYPE: MessageType = MessageType::Receipt;
}
