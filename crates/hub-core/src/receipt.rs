//! Explicit V1 durable-delivery receipt wire body.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, WireBody, private},
    ids::{AccountId, DeliveryId, DeviceId, ManifestId, PacketId},
    limits::RECEIPT_BODY_BYTES,
    message::MessageType,
    wire::{Ed25519Signature, ReceiptStatus, WireVersion},
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptUnsigned {
    pub version: WireVersion,
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub packet_id: PacketId,
    pub sender_account: AccountId,
    pub receiver_account: AccountId,
    pub receiving_device: DeviceId,
    pub receiving_device_generation: u32,
    pub recipient_manifest_id: ManifestId,
    pub receipt_seq: u64,
    pub status: ReceiptStatus,
    pub received_at_ms: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub version: WireVersion,
    pub unsigned: ReceiptUnsigned,
    pub device_signature: Ed25519Signature,
}

impl std::fmt::Debug for ReceiptUnsigned {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ReceiptUnsigned")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Receipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Receipt")
            .field("status", &self.unsigned.status)
            .finish_non_exhaustive()
    }
}

impl ReceiptUnsigned {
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

impl Receipt {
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

impl private::Sealed for ReceiptUnsigned {}

impl CanonicalBody for ReceiptUnsigned {
    const BODY_NAME: &'static str = "receipt-unsigned-v1";
    const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        ReceiptUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid receipt-unsigned-v1"))
    }
}

impl private::Sealed for Receipt {}

impl CanonicalBody for Receipt {
    const BODY_NAME: &'static str = "receipt-v1";
    const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Receipt::validate_shape(self).map_err(|_| CanonicalShapeError::new("invalid receipt-v1"))
    }
}

impl WireBody for Receipt {
    const MESSAGE_TYPE: MessageType = MessageType::Receipt;
}
