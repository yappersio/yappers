//! Bounded V1 outer carriers for later control-protocol schemas.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, LimitError},
    codec::{
        CanonicalBodyV1, CanonicalShapeError, CanonicalWireError, WireBodyV1,
        decode_canonical_body, encode_canonical_body, private,
    },
    device_sync::DeviceSyncRecordV1,
    ids::PairingSessionId,
    limits::{CONTROL_PAYLOAD_BYTES, DEVICE_SYNC_CONTROL_BODY_BYTES},
    mailbox::{MailboxError, MailboxRecordV1},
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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxCommandV1 {
    pub version: WireVersionV1,
    pub command_kind: MailboxCommandCarrierKindV1,
    pub schema_version: u16,
    pub payload: ControlPayloadV1,
}

impl std::fmt::Debug for MailboxCommandV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MailboxCommandV1")
            .field("command_kind", &self.command_kind)
            .field("schema_version", &self.schema_version)
            .finish_non_exhaustive()
    }
}

impl DeviceSyncBodyV1 {
    pub fn from_record(record: &DeviceSyncRecordV1) -> Result<Self, DeviceSyncBodyError> {
        Ok(Self {
            version: WireVersionV1::new(),
            control_kind: DeviceSyncCarrierKindV1::OPAQUE_PAYLOAD,
            schema_version: 1,
            payload: ControlPayloadV1::new(encode_canonical_body(record)?)?,
        })
    }

    pub fn decode_record(&self) -> Result<DeviceSyncRecordV1, DeviceSyncBodyError> {
        self.validate_shape()
            .map_err(DeviceSyncBodyError::InvalidShape)?;
        Ok(decode_canonical_body(self.payload.as_slice())?)
    }

    pub fn validate_shape(&self) -> Result<(), ControlShapeError> {
        if self.schema_version != 1
            || decode_canonical_body::<DeviceSyncRecordV1>(self.payload.as_slice()).is_err()
        {
            return Err(ControlShapeError::InvalidDeviceSyncRecord);
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceSyncBodyError {
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    PayloadLimit(#[from] LimitError),
    #[error("device-sync carrier shape is invalid: {0}")]
    InvalidShape(ControlShapeError),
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
    pub fn from_record(record: &MailboxRecordV1) -> Result<Self, MailboxError> {
        Ok(Self {
            version: WireVersionV1::new(),
            command_kind: MailboxCommandCarrierKindV1::OPAQUE_PAYLOAD,
            schema_version: 1,
            payload: ControlPayloadV1::new(encode_canonical_body(record)?)?,
        })
    }

    pub fn decode_record(&self) -> Result<MailboxRecordV1, MailboxError> {
        if self.schema_version != 1 {
            return Err(MailboxError::UnexpectedRecord);
        }
        Ok(decode_canonical_body(self.payload.as_slice())?)
    }

    pub fn validate_shape(&self) -> Result<(), ControlShapeError> {
        if self.schema_version != 1 {
            return Err(ControlShapeError::InvalidMailboxSchema);
        }
        Ok(())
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
    #[error("mailbox carrier schema version must be exactly one")]
    InvalidMailboxSchema,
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

#[cfg(test)]
mod typed_device_sync_tests {
    use crate::{
        device_sync::{DeviceSyncRecordV1, SyncSessionCloseV1},
        wire::{DeviceSyncRecordKindV1, WireVersionV1},
    };

    use super::*;

    #[test]
    fn typed_device_sync_carrier_round_trips_exact_record() {
        let record = DeviceSyncRecordV1::from_session_close(&SyncSessionCloseV1 {
            version: WireVersionV1::new(),
        })
        .unwrap();
        let carrier = DeviceSyncBodyV1::from_record(&record).unwrap();

        assert_eq!(carrier.version, WireVersionV1::new());
        assert_eq!(
            carrier.control_kind,
            DeviceSyncCarrierKindV1::OPAQUE_PAYLOAD
        );
        assert_eq!(carrier.schema_version, 1);
        assert_eq!(carrier.decode_record().unwrap(), record);
    }

    #[test]
    fn typed_device_sync_carrier_rejects_inner_shape_mismatch() {
        let close = SyncSessionCloseV1 {
            version: WireVersionV1::new(),
        };
        let mut record = DeviceSyncRecordV1::from_session_close(&close).unwrap();
        record.record_kind = DeviceSyncRecordKindV1::SYNC_OPEN;
        assert!(matches!(
            DeviceSyncBodyV1::from_record(&record),
            Err(DeviceSyncBodyError::Canonical(_))
        ));
    }
}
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
