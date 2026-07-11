//! Signed V1 account route card shared through friend codes and QR payloads.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBodyV1, CanonicalShapeError, WireBodyV1, decode_canonical_body, private},
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
    limits::HUB_CARD_NETWORK_BODY_BYTES,
    manifest::{
        DirectAddressesV1, ManifestGovernanceProofV1, ManifestProofBytesV1, RelayUrlsV1,
        TransportBindingV1,
    },
    message::MessageType,
    wire::{Ed25519PublicKeyV1, Ed25519SignatureV1, FriendSubmissionSecretV1, WireVersionV1},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardUnsignedV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub rotation_epoch: u32,
    pub signer_device_id: DeviceId,
    pub signer_device_generation: u32,
    pub signer_public_key: Ed25519PublicKeyV1,
    pub transport_binding: TransportBindingV1,
    pub manifest_id: ManifestId,
    pub manifest_generation: u32,
    pub inline_manifest_proof: Option<ManifestProofBytesV1>,
    pub mailbox_service_endpoint_id: IrohEndpointId,
    pub mailbox_service_direct_addresses: DirectAddressesV1,
    pub mailbox_service_relay_urls: RelayUrlsV1,
    pub mailbox_inbox_id: MailboxInboxId,
    pub friend_submission_secret: FriendSubmissionSecretV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardV1 {
    pub version: WireVersionV1,
    pub unsigned: HubCardUnsignedV1,
    pub device_signature: Ed25519SignatureV1,
}

impl HubCardUnsignedV1 {
    pub fn validate_shape(&self) -> Result<(), HubCardShapeError> {
        self.transport_binding
            .unsigned
            .validate_hint_order()
            .map_err(|_| HubCardShapeError::InvalidTransportBinding)?;
        validate_strict_order(&self.mailbox_service_direct_addresses)
            .map_err(|()| HubCardShapeError::MailboxDirectAddressesNotSortedUnique)?;
        validate_strict_order(&self.mailbox_service_relay_urls)
            .map_err(|()| HubCardShapeError::MailboxRelayUrlsNotSortedUnique)?;

        let binding = &self.transport_binding.unsigned;
        if binding.account_id != self.account_id
            || binding.device_id != self.signer_device_id
            || binding.device_generation != self.signer_device_generation
        {
            return Err(HubCardShapeError::TransportBindingSelectorMismatch);
        }

        if let Some(proof_bytes) = &self.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProofV1>(proof_bytes.as_slice())
                .map_err(|_| HubCardShapeError::InvalidManifestProof)?;
            let manifest = &proof.manifest;
            if manifest.manifest_id != self.manifest_id
                || manifest.id_body.account_id != self.account_id
                || manifest.id_body.generation != self.manifest_generation
                || manifest.id_body.mailbox_inbox_id != self.mailbox_inbox_id
            {
                return Err(HubCardShapeError::ManifestSelectorMismatch);
            }

            let signer = manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|entry| entry.device_id == self.signer_device_id)
                .ok_or(HubCardShapeError::SignerNotActive)?;
            if signer.device_generation != self.signer_device_generation
                || signer.signing_public_key != self.signer_public_key
            {
                return Err(HubCardShapeError::SignerManifestMismatch);
            }
            let baseline_generation = signer.transport_binding.unsigned.addressing_generation;
            let advertised_generation = self.transport_binding.unsigned.addressing_generation;
            if advertised_generation < baseline_generation {
                return Err(HubCardShapeError::TransportBindingRollback);
            }
            if advertised_generation == baseline_generation
                && signer.transport_binding != self.transport_binding
            {
                return Err(HubCardShapeError::TransportBindingConflict);
            }
            if manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id != self.signer_device_id
                        && entry.transport_binding.unsigned.iroh_endpoint_id
                            == self.transport_binding.unsigned.iroh_endpoint_id
                })
            {
                return Err(HubCardShapeError::TransportEndpointAlias);
            }
        }

        Ok(())
    }
}

impl HubCardV1 {
    pub fn validate_shape(&self) -> Result<(), HubCardShapeError> {
        self.unsigned.validate_shape()
    }
}

fn validate_strict_order<T, const N: usize>(values: &BoundedVec<T, N>) -> Result<(), ()>
where
    T: AsRef<str>,
{
    if values
        .as_slice()
        .windows(2)
        .all(|pair| pair[0].as_ref() < pair[1].as_ref())
    {
        Ok(())
    } else {
        Err(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HubCardShapeError {
    #[error("transport binding hints or generations are invalid")]
    InvalidTransportBinding,
    #[error("transport binding account/device selector does not match HubCard signer")]
    TransportBindingSelectorMismatch,
    #[error("mailbox direct addresses must be strictly sorted and unique")]
    MailboxDirectAddressesNotSortedUnique,
    #[error("mailbox relay URLs must be strictly sorted and unique")]
    MailboxRelayUrlsNotSortedUnique,
    #[error("inline manifest proof is not canonical or internally valid")]
    InvalidManifestProof,
    #[error("inline manifest proof does not match HubCard manifest selectors")]
    ManifestSelectorMismatch,
    #[error("HubCard signer is not active in the inline manifest proof")]
    SignerNotActive,
    #[error("HubCard signer key or generation does not match inline manifest proof")]
    SignerManifestMismatch,
    #[error("HubCard transport binding is older than the manifest baseline")]
    TransportBindingRollback,
    #[error("HubCard transport binding conflicts with the manifest at the same generation")]
    TransportBindingConflict,
    #[error("HubCard transport binding aliases another active device endpoint")]
    TransportEndpointAlias,
}

impl private::Sealed for HubCardUnsignedV1 {}

impl CanonicalBodyV1 for HubCardUnsignedV1 {
    const BODY_NAME: &'static str = "hub-card-unsigned-v1";
    const MAX_BODY_BYTES: usize = HUB_CARD_NETWORK_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        HubCardUnsignedV1::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid hub-card-unsigned-v1"))
    }
}

impl private::Sealed for HubCardV1 {}

impl CanonicalBodyV1 for HubCardV1 {
    const BODY_NAME: &'static str = "hub-card-v1";
    const MAX_BODY_BYTES: usize = HUB_CARD_NETWORK_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        HubCardV1::validate_shape(self).map_err(|_| CanonicalShapeError::new("invalid hub-card-v1"))
    }
}

impl WireBodyV1 for HubCardV1 {
    const MESSAGE_TYPE: MessageType = MessageType::HubCard;
}
