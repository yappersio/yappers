//! Bounded V1 outer carriers for later control-protocol schemas.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedBytes,
    codec::{CanonicalBodyV1, CanonicalShapeError, WireBodyV1, decode_canonical_body, private},
    device_sync::DeviceSyncRecordV1,
    ids::PairingSessionId,
    limits::{CONTROL_PAYLOAD_BYTES, DEVICE_SYNC_CONTROL_BODY_BYTES},
    message::MessageType,
    wire::{
        DeviceSyncCarrierKindV1, MailboxCommandCarrierKindV1, PairingCarrierKindV1, WireVersionV1,
    },
};

pub type ControlPayloadV1 = BoundedBytes<CONTROL_PAYLOAD_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSyncBodyV1 {
    pub version: WireVersionV1,
    pub control_kind: DeviceSyncCarrierKindV1,
    pub schema_version: u16,
    pub payload: ControlPayloadV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBodyV1 {
    pub version: WireVersionV1,
    pub control_kind: PairingCarrierKindV1,
    pub session_id: PairingSessionId,
    pub expires_at_ms: u64,
    pub schema_version: u16,
    pub payload: ControlPayloadV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxCommandV1 {
    pub version: WireVersionV1,
    pub command_kind: MailboxCommandCarrierKindV1,
    pub schema_version: u16,
    pub payload: ControlPayloadV1,
}

impl DeviceSyncBodyV1 {
    pub fn validate_shape(&self) -> Result<(), ControlShapeError> {
        if self.schema_version != 1
            || decode_canonical_body::<DeviceSyncRecordV1>(self.payload.as_slice()).is_err()
        {
            return Err(ControlShapeError::InvalidDeviceSyncRecord);
        }
        Ok(())
    }
}

impl PairingBodyV1 {
    pub fn validate_shape(&self) -> Result<(), ControlShapeError> {
        validate_schema_version(self.schema_version)?;
        if self.expires_at_ms == 0 {
            return Err(ControlShapeError::ZeroPairingExpiry);
        }
        Ok(())
    }
}

impl MailboxCommandV1 {
    pub fn validate_shape(&self) -> Result<(), ControlShapeError> {
        validate_schema_version(self.schema_version)
    }
}

fn validate_schema_version(schema_version: u16) -> Result<(), ControlShapeError> {
    if schema_version == 0 {
        return Err(ControlShapeError::ZeroSchemaVersion);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ControlShapeError {
    #[error("control schema version must be at least one")]
    ZeroSchemaVersion,
    #[error("device-sync carrier does not contain a valid V1 record")]
    InvalidDeviceSyncRecord,
    #[error("pairing expiry must be nonzero")]
    ZeroPairingExpiry,
}

macro_rules! canonical_control_body {
    ($type:ty, $name:literal, $message_type:expr, $validator:path) => {
        impl private::Sealed for $type {}

        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = DEVICE_SYNC_CONTROL_BODY_BYTES;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                $validator(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }

        impl WireBodyV1 for $type {
            const MESSAGE_TYPE: MessageType = $message_type;
        }
    };
}

canonical_control_body!(
    DeviceSyncBodyV1,
    "device-sync-body-v1",
    MessageType::DeviceSync,
    DeviceSyncBodyV1::validate_shape
);
canonical_control_body!(
    PairingBodyV1,
    "pairing-body-v1",
    MessageType::Pairing,
    PairingBodyV1::validate_shape
);
canonical_control_body!(
    MailboxCommandV1,
    "mailbox-command-v1",
    MessageType::MailboxCommand,
    MailboxCommandV1::validate_shape
);
