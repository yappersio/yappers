//! Explicit V1 durable-delivery receipt wire body.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, WireBody, extensions, private},
    ids::{AccountId, DeliveryId, DeviceId, ManifestId, PacketId},
    limits::{RECEIPT_BODY_BYTES, SMALL_EXTENSION_BYTES},
    message::MessageType,
    wire::{Ed25519Signature, ReceiptStatus, WireVersion},
};

extensions! {
    /// A receipt's extension region (P-FORWARD-COMPAT).
    pub struct ReceiptUnsignedExt {
        /// P-DM-RECEIPT-OWNER: the device that authored the answered packet. A mailbox leases
        /// the receipt to that device only; without it, any device of the sender account may.
        2 => author_device: ReceiptAuthorDevice,
    }
}

/// The authoring device of the packet a receipt answers, as its envelope names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReceiptAuthorDevice {
    pub device_id: DeviceId,
    pub device_generation: u32,
}

impl ReceiptUnsignedExt {
    /// The region of a receipt owed to the device that authored the answered packet.
    #[must_use]
    pub fn owed_to(device_id: DeviceId, device_generation: u32) -> Self {
        Self {
            author_device: Some(ReceiptAuthorDevice {
                device_id,
                device_generation,
            }),
            ..Self::default()
        }
    }
}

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
    pub ext: ReceiptUnsignedExt,
}

/// A device-signed receipt. Its encoding keeps the layout it shipped with, `version`, the core
/// fields of `unsigned`, then `device_signature`, and appends the region of `unsigned` after the
/// signature, so the region ends the receipt and every receipt stored without one still reads
/// (P-FORWARD-COMPAT placement rule).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "ReceiptLayout", into = "ReceiptLayout")]
pub struct Receipt {
    pub version: WireVersion,
    pub unsigned: ReceiptUnsigned,
    pub device_signature: Ed25519Signature,
}

/// The wire layout of a [`Receipt`].
#[derive(Serialize, Deserialize)]
struct ReceiptLayout {
    version: WireVersion,
    unsigned_version: WireVersion,
    delivery_id: DeliveryId,
    delivery_revision: u32,
    packet_id: PacketId,
    sender_account: AccountId,
    receiver_account: AccountId,
    receiving_device: DeviceId,
    receiving_device_generation: u32,
    recipient_manifest_id: ManifestId,
    receipt_seq: u64,
    status: ReceiptStatus,
    received_at_ms: u64,
    device_signature: Ed25519Signature,
    ext: ReceiptUnsignedExt,
}

impl From<Receipt> for ReceiptLayout {
    fn from(receipt: Receipt) -> Self {
        let unsigned = receipt.unsigned;
        Self {
            version: receipt.version,
            unsigned_version: unsigned.version,
            delivery_id: unsigned.delivery_id,
            delivery_revision: unsigned.delivery_revision,
            packet_id: unsigned.packet_id,
            sender_account: unsigned.sender_account,
            receiver_account: unsigned.receiver_account,
            receiving_device: unsigned.receiving_device,
            receiving_device_generation: unsigned.receiving_device_generation,
            recipient_manifest_id: unsigned.recipient_manifest_id,
            receipt_seq: unsigned.receipt_seq,
            status: unsigned.status,
            received_at_ms: unsigned.received_at_ms,
            device_signature: receipt.device_signature,
            ext: unsigned.ext,
        }
    }
}

impl From<ReceiptLayout> for Receipt {
    fn from(layout: ReceiptLayout) -> Self {
        Self {
            version: layout.version,
            unsigned: ReceiptUnsigned {
                version: layout.unsigned_version,
                delivery_id: layout.delivery_id,
                delivery_revision: layout.delivery_revision,
                packet_id: layout.packet_id,
                sender_account: layout.sender_account,
                receiver_account: layout.receiver_account,
                receiving_device: layout.receiving_device,
                receiving_device_generation: layout.receiving_device_generation,
                recipient_manifest_id: layout.recipient_manifest_id,
                receipt_seq: layout.receipt_seq,
                status: layout.status,
                received_at_ms: layout.received_at_ms,
                ext: layout.ext,
            },
            device_signature: layout.device_signature,
        }
    }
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
        if self
            .ext
            .author_device
            .is_some_and(|author| author.device_generation == 0)
        {
            return Err(ReceiptShapeError::ZeroAuthorDeviceGeneration);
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
    #[error("receipt author device generation must be at least one")]
    ZeroAuthorDeviceGeneration,
}

impl private::Sealed for ReceiptUnsigned {}

impl CanonicalBody for ReceiptUnsigned {
    const BODY_NAME: &'static str = "receipt-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        ReceiptUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid receipt-unsigned-v1"))
    }
}

impl private::Sealed for Receipt {}

impl CanonicalBody for Receipt {
    const BODY_NAME: &'static str = "receipt-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.unsigned.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Receipt::validate_shape(self).map_err(|_| CanonicalShapeError::new("invalid receipt-v1"))
    }
}

impl WireBody for Receipt {
    const MESSAGE_TYPE: MessageType = MessageType::Receipt;
}
