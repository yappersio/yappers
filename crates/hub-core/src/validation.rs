//! Shared stable-device authority validation.

use crate::{
    ids::{AccountId, DeviceId, IrohEndpointId},
    wire::{Ed25519PublicKey, X25519PublicKey},
};

#[must_use]
pub(crate) fn require_nonzero(bytes: &[u8]) -> bool {
    bytes.iter().any(|byte| *byte != 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceSelectorIssue {
    AccountId,
    DeviceId,
    DeviceGeneration,
}

pub(crate) fn validate_device_selector(
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<(), DeviceSelectorIssue> {
    if !require_nonzero(account_id.as_bytes()) {
        return Err(DeviceSelectorIssue::AccountId);
    }
    if !require_nonzero(device_id.as_bytes()) {
        return Err(DeviceSelectorIssue::DeviceId);
    }
    if device_generation == 0 {
        return Err(DeviceSelectorIssue::DeviceGeneration);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StableDeviceAuthorityIssue {
    DeviceId,
    DeviceGeneration,
    SigningPublicKey,
    EncryptionPublicKey,
    IrohEndpointId,
}

pub(crate) fn validate_stable_device_authority(
    device_id: DeviceId,
    device_generation: u32,
    signing_public_key: Ed25519PublicKey,
    encryption_public_key: X25519PublicKey,
    iroh_endpoint_id: IrohEndpointId,
) -> Result<(), StableDeviceAuthorityIssue> {
    if !require_nonzero(device_id.as_bytes()) {
        return Err(StableDeviceAuthorityIssue::DeviceId);
    }
    if device_generation == 0 {
        return Err(StableDeviceAuthorityIssue::DeviceGeneration);
    }
    if !require_nonzero(signing_public_key.as_bytes()) {
        return Err(StableDeviceAuthorityIssue::SigningPublicKey);
    }
    if !require_nonzero(encryption_public_key.as_bytes()) {
        return Err(StableDeviceAuthorityIssue::EncryptionPublicKey);
    }
    if !require_nonzero(iroh_endpoint_id.as_bytes()) {
        return Err(StableDeviceAuthorityIssue::IrohEndpointId);
    }
    Ok(())
}
