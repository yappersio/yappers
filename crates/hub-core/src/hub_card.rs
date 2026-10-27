//! Signed V1 account route card shared through friend codes and QR payloads.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, WireBody, decode_canonical_body, private},
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
    limits::HUB_CARD_NETWORK_BODY_BYTES,
    manifest::{
        DeviceRouteEnvelope, DirectAddresses, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls,
    },
    message::MessageType,
    wire::{Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, WireVersion},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardUnsigned {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub rotation_epoch: u32,
    pub signer_device_id: DeviceId,
    pub signer_device_generation: u32,
    pub signer_public_key: Ed25519PublicKey,
    pub iroh_endpoint_id: IrohEndpointId,
    pub route: Option<DeviceRouteEnvelope>,
    pub manifest_id: ManifestId,
    pub manifest_generation: u32,
    pub inline_manifest_proof: Option<ManifestProofBytes>,
    pub mailbox_service_endpoint_id: IrohEndpointId,
    pub mailbox_service_direct_addresses: DirectAddresses,
    pub mailbox_service_relay_urls: RelayUrls,
    pub mailbox_inbox_id: MailboxInboxId,
    pub friend_submission_secret: FriendSubmissionSecret,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCard {
    pub version: WireVersion,
    pub unsigned: HubCardUnsigned,
    pub device_signature: Ed25519Signature,
}

impl HubCardUnsigned {
    pub fn validate_shape(&self) -> Result<(), HubCardShapeError> {
        validate_strict_order(&self.mailbox_service_direct_addresses)
            .map_err(|()| HubCardShapeError::MailboxDirectAddressesNotSortedUnique)?;
        validate_strict_order(&self.mailbox_service_relay_urls)
            .map_err(|()| HubCardShapeError::MailboxRelayUrlsNotSortedUnique)?;

        if let Some(route) = &self.route {
            route
                .validate_shape()
                .map_err(|_| HubCardShapeError::InvalidDeviceRoute)?;
            if route.unsigned.account_id != self.account_id
                || route.unsigned.device_id != self.signer_device_id
                || route.unsigned.device_generation != self.signer_device_generation
            {
                return Err(HubCardShapeError::DeviceRouteSelectorMismatch);
            }
        }

        if let Some(proof_bytes) = &self.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
                .map_err(|_| HubCardShapeError::InvalidManifestProof)?;
            let manifest = proof
                .manifest
                .decode()
                .map_err(|_| HubCardShapeError::InvalidManifestProof)?;
            if manifest.manifest_id != self.manifest_id
                || manifest.id_body.account_id != self.account_id
                || manifest.id_body.generation != self.manifest_generation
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
                || signer.iroh_endpoint_id != self.iroh_endpoint_id
            {
                return Err(HubCardShapeError::SignerManifestMismatch);
            }
        }

        Ok(())
    }
}

impl HubCard {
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
    #[error("device route shape is invalid")]
    InvalidDeviceRoute,
    #[error("device route account/device selector does not match HubCard signer")]
    DeviceRouteSelectorMismatch,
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
}

impl private::Sealed for HubCardUnsigned {}

impl CanonicalBody for HubCardUnsigned {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        if let Some(nested_0) = &value.route {
            crate::codec::validate_nested_body(nested_0)?;
        }
        Ok(())
    }

    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "hub-card-unsigned-v1";
    const MAX_BODY_BYTES: usize = HUB_CARD_NETWORK_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        HubCardUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid hub-card-unsigned-v1"))
    }
}

impl private::Sealed for HubCard {}

impl CanonicalBody for HubCard {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.unsigned)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "hub-card-v1";
    const MAX_BODY_BYTES: usize = HUB_CARD_NETWORK_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        HubCard::validate_shape(self).map_err(|_| CanonicalShapeError::new("invalid hub-card-v1"))
    }
}

impl WireBody for HubCard {
    const MESSAGE_TYPE: MessageType = MessageType::HubCard;
}
