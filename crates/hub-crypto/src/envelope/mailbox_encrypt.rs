//! Current manifests supply exact selectors to the existing packet sealing primitive.
//! Callers first establish complete account authority; no signed bytes are translated.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::{PacketMetadata, PacketParties, encrypt_packet_prevalidated, validate_metadata};
use crate::{CryptoError, DeviceKeyBundle, EntropySource};
use hub_core::{
    account_format_next::DeviceManifest,
    codec::{decode_canonical_body, encode_canonical_body},
    manifest::ActiveDeviceEntry,
    packet::PacketEnvelope,
    wire::PacketNonce,
};

/// Seals once for every active recipient in the caller's authenticated current manifest.
/// Exact manifest IDs and existing packet/AAD/signature domains are preserved.
pub fn encrypt_mailbox_packet(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifest,
    recipient_manifest: &DeviceManifest,
    metadata: PacketMetadata,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelope, CryptoError> {
    let mut nonce = [0; 24];
    entropy.fill(&mut nonce)?;
    encrypt_mailbox_packet_for_devices(
        sender,
        sender_manifest,
        recipient_manifest,
        recipient_manifest.id_body.active_devices.as_slice(),
        metadata,
        PacketNonce::from_bytes(nonce),
        plaintext,
        entropy,
    )
}

/// Seals for an exact served subset of the authenticated current recipient snapshot.
/// Own-history callers omit the author. Retries retain this returned packet unchanged.
#[allow(clippy::too_many_arguments)]
pub fn encrypt_mailbox_packet_for_devices(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifest,
    recipient_manifest: &DeviceManifest,
    recipients: &[ActiveDeviceEntry],
    metadata: PacketMetadata,
    nonce: PacketNonce,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelope, CryptoError> {
    for manifest in [sender_manifest, recipient_manifest] {
        // Canonical validation refuses unknown critical authority and retains
        // optional manifest fields in the exact ID checked by validate_integrity.
        let bytes =
            encode_canonical_body(manifest).map_err(|_| CryptoError::InvalidProtocolBody)?;
        let _: DeviceManifest =
            decode_canonical_body(&bytes).map_err(|_| CryptoError::InvalidProtocolBody)?;
        manifest
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
    }
    if !sender_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == sender.device_id()
                && entry.device_generation == sender.generation()
                && entry.signing_public_key == sender.signing_key().public_key()
                && entry.encryption_public_key == sender.encryption_key().public_key()
        })
    {
        return Err(CryptoError::SelectorMismatch);
    }
    validate_metadata(&metadata)?;
    if plaintext.len() > hub_core::limits::INLINE_PLAINTEXT_PAYLOAD_BYTES {
        return Err(CryptoError::PayloadTooLarge);
    }
    if recipients.is_empty() {
        return Err(CryptoError::EmptyRecipients);
    }
    let active = recipient_manifest.id_body.active_devices.as_slice();
    if !recipients
        .iter()
        .all(|recipient| active.contains(recipient))
    {
        return Err(CryptoError::SelectorMismatch);
    }
    encrypt_packet_prevalidated(
        sender,
        PacketParties {
            sender_account: sender_manifest.id_body.account_id,
            recipient_account: recipient_manifest.id_body.account_id,
            sender_manifest: sender_manifest.manifest_id,
            recipient_manifest: recipient_manifest.manifest_id,
        },
        recipients,
        metadata,
        nonce,
        plaintext,
        entropy,
    )
}

#[cfg(test)]
mod tests;
