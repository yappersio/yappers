//! Portable mailbox author evidence reuses the house recipient-slot and receipt primitives.

use crate::mailbox_next::VerifiedPacketArtifact;
use crate::{CryptoError, DeviceKeyBundle, VerifiedPacket, VerifiedReceipt};
use hub_core::{
    ids::AccountId,
    receipt::{ReceiptUnsigned, ReceiptUnsignedExt},
    wire::{ReceiptStatus, WireVersion},
};

/// Opens an already authenticated packet for this local device without a sender
/// manifest download. The closed artifact proves root/activation/known-revocation,
/// packet signature and sender-manifest binding; the recipient slot supplies the
/// actual device addressing and AEAD proof. Local lifecycle authorization remains
/// the caller's responsibility, as with the existing packet receive API.
pub fn decrypt_verified_mailbox_packet(
    recipient: &DeviceKeyBundle,
    recipient_account: AccountId,
    artifact: &VerifiedPacketArtifact,
    now_ms: u64,
) -> Result<VerifiedPacket, CryptoError> {
    let envelope = artifact.packet();
    if envelope.to_account != recipient_account {
        return Err(CryptoError::SelectorMismatch);
    }
    if envelope
        .expires_at_ms
        .is_some_and(|expiry| expiry <= now_ms)
    {
        return Err(CryptoError::PacketExpired);
    }
    let plaintext = super::open_recipient_slot(recipient, envelope)?;
    Ok(VerifiedPacket {
        envelope: envelope.clone(),
        plaintext,
        receiver_account: recipient_account,
        receiving_device: recipient.device_id(),
        receiving_device_generation: recipient.generation(),
    })
}

/// Builds the private house inbox durability artifact for an addressed packet.
/// This is not permission to emit a delivery signal: mailbox receipt preference
/// independently controls live/deferred wire receipts, including duplicate paths.
pub fn local_mailbox_receipt(
    recipient: &DeviceKeyBundle,
    packet: &VerifiedPacket,
    receipt_seq: u64,
    received_at_ms: u64,
) -> Result<VerifiedReceipt, CryptoError> {
    if packet.receiving_device() != recipient.device_id()
        || packet.receiving_device_generation() != recipient.generation()
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let envelope = packet.envelope();
    VerifiedReceipt::from_local_device(
        recipient,
        ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: envelope.delivery_id,
            delivery_revision: envelope.delivery_revision,
            packet_id: envelope.packet_id,
            sender_account: envelope.from_account,
            receiver_account: envelope.to_account,
            receiving_device: recipient.device_id(),
            receiving_device_generation: recipient.generation(),
            recipient_manifest_id: envelope.recipient_manifest_id,
            receipt_seq,
            status: ReceiptStatus::RECEIVED,
            received_at_ms,
            ext: ReceiptUnsignedExt::owed_to(envelope.from_device, envelope.from_device_generation),
        },
    )
}
