//! Bounded outer carriers for pairing and mailbox control protocols.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedBytes,
    codec::{
        CanonicalBodyV1, CanonicalShapeError, WireBodyV1, decode_canonical_body,
        encode_canonical_body, private,
    },
    ids::PairingSessionId,
    limits::{CONTROL_PAYLOAD_BYTES, DEVICE_SYNC_CONTROL_BODY_BYTES},
    mailbox::{MailboxError, MailboxRecord},
    message::MessageType,
    wire::{MailboxCommandCarrierKind, PairingCarrierKindV1, WireVersionV1},
};

pub type ControlPayloadV1 = BoundedBytes<CONTROL_PAYLOAD_BYTES>;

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
pub struct MailboxCommand {
    pub version: WireVersionV1,
    pub command_kind: MailboxCommandCarrierKind,
    pub schema_version: u16,
    pub payload: ControlPayloadV1,
}

impl std::fmt::Debug for MailboxCommand {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MailboxCommand")
            .field("command_kind", &self.command_kind)
            .field("schema_version", &self.schema_version)
            .finish_non_exhaustive()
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

impl MailboxCommand {
    pub fn from_record(record: &MailboxRecord) -> Result<Self, MailboxError> {
        Ok(Self {
            version: WireVersionV1::new(),
            command_kind: MailboxCommandCarrierKind::OPAQUE_PAYLOAD,
            schema_version: 1,
            payload: ControlPayloadV1::new(encode_canonical_body(record)?)?,
        })
    }

    pub fn decode_record(&self) -> Result<MailboxRecord, MailboxError> {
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
    PairingBodyV1,
    "pairing-body-v1",
    MessageType::Pairing,
    PairingBodyV1::validate_shape
);
canonical_control_body!(
    MailboxCommand,
    "mailbox-command-v1",
    MessageType::MailboxCommand,
    MailboxCommand::validate_shape
);
