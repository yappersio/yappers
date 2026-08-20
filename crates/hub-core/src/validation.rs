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
    ZeroAccountId,
    ZeroDeviceId,
    ZeroDeviceGeneration,
}

pub(crate) fn validate_device_selector(
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<(), DeviceSelectorIssue> {
    if !require_nonzero(account_id.as_bytes()) {
        return Err(DeviceSelectorIssue::ZeroAccountId);
    }
    if !require_nonzero(device_id.as_bytes()) {
        return Err(DeviceSelectorIssue::ZeroDeviceId);
    }
    if device_generation == 0 {
        return Err(DeviceSelectorIssue::ZeroDeviceGeneration);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StableDeviceAuthorityIssue {
    ZeroDeviceId,
    ZeroDeviceGeneration,
    ZeroSigningPublicKey,
    ZeroEncryptionPublicKey,
    ZeroIrohEndpointId,
}

pub(crate) fn validate_stable_device_authority(
    device_id: DeviceId,
    device_generation: u32,
    signing_public_key: Ed25519PublicKey,
    encryption_public_key: X25519PublicKey,
    iroh_endpoint_id: IrohEndpointId,
) -> Result<(), StableDeviceAuthorityIssue> {
    if !require_nonzero(device_id.as_bytes()) {
        return Err(StableDeviceAuthorityIssue::ZeroDeviceId);
    }
    if device_generation == 0 {
        return Err(StableDeviceAuthorityIssue::ZeroDeviceGeneration);
    }
    if !require_nonzero(signing_public_key.as_bytes()) {
        return Err(StableDeviceAuthorityIssue::ZeroSigningPublicKey);
    }
    if !require_nonzero(encryption_public_key.as_bytes()) {
        return Err(StableDeviceAuthorityIssue::ZeroEncryptionPublicKey);
    }
    if !require_nonzero(iroh_endpoint_id.as_bytes()) {
        return Err(StableDeviceAuthorityIssue::ZeroIrohEndpointId);
    }
    Ok(())
}
