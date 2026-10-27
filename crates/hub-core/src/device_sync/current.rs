//! Existing own-account DeviceSync envelopes with open mailbox record kinds.
//!
//! This pure carrier adds kind 5 state pages and kind 6 later-slot
//! proposals. It preserves existing field layouts, bounds and E1024 regions;
//! own-account session authentication and atomic installation remain external.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::DeviceSyncError;
use crate::{
    bounded::BoundedBytes,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, OpaqueExtensions, bounded_bytes,
        canonical_body, decode_canonical_body, encode_canonical_body,
    },
    device_sync::{AutomergeSyncMessage, SyncOpen, SyncSessionClose, SyncSessionError},
    limits::{
        CONTROL_PAYLOAD_BYTES, DEVICE_SYNC_CONTROL_BODY_BYTES, DEVICE_SYNC_RECORD_PAYLOAD_BYTES,
    },
    mailbox_next::{
        bootstrap::{SlotProposalBatch, SlotProposalPurpose},
        sync_types::MailboxStatePage,
    },
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

crate::wire::open_u16_registry!(
    /// Own-account sync record semantics, preserving existing codes.
    DeviceSyncRecordKind { SYNC_OPEN = 1, AUTOMERGE_MESSAGE = 2, SESSION_CLOSE = 3, SESSION_ERROR = 4, MAILBOX_STATE = 5, SLOT_PROPOSALS = 6 }
);
impl crate::codec::ValidateField for DeviceSyncRecordKind {}

crate::wire::open_u16_registry!(
    /// Open outer own-account sync carrier.
    DeviceSyncCarrierKind { OPAQUE_PAYLOAD = 1 }
);
impl crate::codec::ValidateField for DeviceSyncCarrierKind {}

/// Existing inner record shape, with open canonical u16 record kinds.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSyncRecord {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Records 1-4 retain their meaning; 5 state page, 6 later slot proposals.
    pub record_kind: DeviceSyncRecordKind,
    /// Existing selected-body schema, one for the defined record kinds.
    pub schema_version: u16,
    /// Exact canonical selected body; this byte string supplies its CB boundary.
    pub payload: BoundedBytes<DEVICE_SYNC_RECORD_PAYLOAD_BYTES>,
    /// Existing final E1024 extension region.
    pub ext: OpaqueExtensions,
}

/// Existing outer own-account session body, preserving opaque carrier code 1.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSyncBody {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Open outer carrier code; the current opaque-record carrier is one.
    pub control_kind: DeviceSyncCarrierKind,
    /// Existing selected carrier schema, one for the current carrier.
    pub schema_version: u16,
    /// Exact canonical DeviceSyncRecord, with its own bounded byte boundary.
    pub payload: BoundedBytes<CONTROL_PAYLOAD_BYTES>,
    /// Existing final E1024 extension region.
    pub ext: OpaqueExtensions,
}

impl DeviceSyncRecord {
    /// Wraps one bounded state page; full state is never embedded in bootstrap.
    pub fn from_mailbox_state_page(page: &MailboxStatePage) -> Result<Self, CanonicalWireError> {
        Self::from_body(DeviceSyncRecordKind::MAILBOX_STATE, page)
    }

    /// Wraps an understood later-enrollment batch, never a pairing-purpose batch.
    pub fn from_slot_proposals(batch: &SlotProposalBatch) -> Result<Self, CanonicalWireError> {
        Self::from_body(DeviceSyncRecordKind::SLOT_PROPOSALS, batch)
    }

    fn from_body<T: CanonicalBody>(
        kind: DeviceSyncRecordKind,
        body: &T,
    ) -> Result<Self, CanonicalWireError> {
        let value = Self {
            version: WireVersion::new(),
            record_kind: kind,
            schema_version: 1,
            payload: bounded_bytes(encode_canonical_body(body)?, Self::BODY_NAME)?,
            ext: Default::default(),
        };
        decode_canonical_body(&encode_canonical_body(&value)?)
    }

    /// Decodes kind 5 while retaining typed Unknown for future child semantics.
    pub fn decode_mailbox_state_page(&self) -> Result<MailboxStatePage, CanonicalWireError> {
        self.decode_body(DeviceSyncRecordKind::MAILBOX_STATE)
    }

    /// Decodes kind 6 after checking the later-enrollment purpose.
    pub fn decode_slot_proposals(&self) -> Result<SlotProposalBatch, CanonicalWireError> {
        self.decode_body(DeviceSyncRecordKind::SLOT_PROPOSALS)
    }

    fn decode_body<T: CanonicalBody>(
        &self,
        expected: DeviceSyncRecordKind,
    ) -> Result<T, CanonicalWireError> {
        let bytes = encode_canonical_body(self)?;
        decode_canonical_body::<Self>(&bytes)?;
        if self.record_kind != expected {
            return Err(invalid(
                Self::BODY_NAME,
                "unexpected device-sync record kind",
            ));
        }
        decode_canonical_body(self.payload.as_slice())
    }

    /// Checks only the selected record semantics; current unknowns never become corruption.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !self.record_kind.is_known() {
            return Err(CanonicalShapeError::unknown(self.record_kind.code()));
        }
        if self.schema_version != 1 {
            return Err(CanonicalShapeError::new(
                "unsupported device-sync record schema",
            ));
        }
        let bytes = self.payload.as_slice();
        let result = match self.record_kind {
            DeviceSyncRecordKind::SYNC_OPEN => decode_canonical_body::<SyncOpen>(bytes).map(|_| ()),
            DeviceSyncRecordKind::AUTOMERGE_MESSAGE => {
                decode_canonical_body::<AutomergeSyncMessage>(bytes).map(|_| ())
            }
            DeviceSyncRecordKind::SESSION_CLOSE => {
                decode_canonical_body::<SyncSessionClose>(bytes).map(|_| ())
            }
            DeviceSyncRecordKind::SESSION_ERROR => {
                decode_canonical_body::<SyncSessionError>(bytes).map(|_| ())
            }
            DeviceSyncRecordKind::MAILBOX_STATE => {
                decode_canonical_body::<MailboxStatePage>(bytes).map(|_| ())
            }
            DeviceSyncRecordKind::SLOT_PROPOSALS => {
                let batch = decode_canonical_body::<SlotProposalBatch>(bytes)
                    .map_err(crate::codec::child_error)?;
                if batch.purpose != SlotProposalPurpose::ENROLLMENT {
                    return Err(CanonicalShapeError::new(
                        "DeviceSync slot proposals require later enrollment",
                    ));
                }
                Ok(())
            }
            _ => return Err(CanonicalShapeError::unknown(self.record_kind.code())),
        };
        result.map_err(crate::codec::child_error)
    }
}

impl DeviceSyncBody {
    /// Wraps an understood record in the existing opaque carrier.
    pub fn from_record(record: &DeviceSyncRecord) -> Result<Self, DeviceSyncError> {
        let value = Self {
            version: WireVersion::new(),
            control_kind: DeviceSyncCarrierKind::OPAQUE_PAYLOAD,
            schema_version: 1,
            payload: bounded_bytes(encode_canonical_body(record)?, Self::BODY_NAME)?,
            ext: Default::default(),
        };
        Ok(decode_canonical_body(&encode_canonical_body(&value)?)?)
    }

    /// Returns its exact selected record after validating outer and child extensions.
    pub fn decode_record(&self) -> Result<DeviceSyncRecord, DeviceSyncError> {
        decode_canonical_body::<Self>(&encode_canonical_body(self)?)?;
        Ok(decode_canonical_body(self.payload.as_slice())?)
    }

    /// Propagates an unknown record kind or child critical field as safe Unknown.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.control_kind != DeviceSyncCarrierKind::OPAQUE_PAYLOAD {
            return Err(CanonicalShapeError::unknown(self.control_kind.code()));
        }
        if self.schema_version != 1 {
            return Err(CanonicalShapeError::new(
                "unsupported device-sync carrier schema",
            ));
        }
        decode_canonical_body::<DeviceSyncRecord>(self.payload.as_slice())
            .map(|_| ())
            .map_err(crate::codec::child_error)
    }
}

fn invalid(body_name: &'static str, reason: &'static str) -> CanonicalWireError {
    CanonicalWireError::InvalidShape {
        body_name,
        error: CanonicalShapeError::new(reason),
    }
}

canonical_body!(DeviceSyncRecord, "device-sync-record-v1", CONTROL_PAYLOAD_BYTES,
    DeviceSyncRecord::validate_shape => |error| error; ext = 1024);
canonical_body!(DeviceSyncBody, "device-sync-body-v1", DEVICE_SYNC_CONTROL_BODY_BYTES,
    DeviceSyncBody::validate_shape => |error| error; ext = 1024;
    wire = crate::message::MessageType::DeviceSync);

impl DeviceSyncRecord {
    /// Wraps the existing sync open body without changing its canonical bytes.
    pub fn from_sync_open(open: &SyncOpen) -> Result<Self, DeviceSyncError> {
        Self::from_body(DeviceSyncRecordKind::SYNC_OPEN, open).map_err(DeviceSyncError::from)
    }

    /// Wraps the existing automerge message body without changing its canonical bytes.
    pub fn from_automerge_message(message: &AutomergeSyncMessage) -> Result<Self, DeviceSyncError> {
        Self::from_body(DeviceSyncRecordKind::AUTOMERGE_MESSAGE, message)
            .map_err(DeviceSyncError::from)
    }

    /// Wraps the existing session close body without changing its canonical bytes.
    pub fn from_session_close(close: &SyncSessionClose) -> Result<Self, DeviceSyncError> {
        Self::from_body(DeviceSyncRecordKind::SESSION_CLOSE, close).map_err(DeviceSyncError::from)
    }

    /// Wraps the existing session error body without changing its canonical bytes.
    pub fn from_session_error(error: &SyncSessionError) -> Result<Self, DeviceSyncError> {
        Self::from_body(DeviceSyncRecordKind::SESSION_ERROR, error).map_err(DeviceSyncError::from)
    }

    /// Decodes the existing sync open body with exact kind and current semantic checks.
    pub fn decode_sync_open(&self) -> Result<SyncOpen, DeviceSyncError> {
        self.decode_basic(DeviceSyncRecordKind::SYNC_OPEN)
    }

    /// Decodes the existing automerge message body with exact kind and current semantic checks.
    pub fn decode_automerge_message(&self) -> Result<AutomergeSyncMessage, DeviceSyncError> {
        self.decode_basic(DeviceSyncRecordKind::AUTOMERGE_MESSAGE)
    }

    /// Decodes the existing session close body with exact kind and current semantic checks.
    pub fn decode_session_close(&self) -> Result<SyncSessionClose, DeviceSyncError> {
        self.decode_basic(DeviceSyncRecordKind::SESSION_CLOSE)
    }

    /// Decodes the existing session error body with exact kind and current semantic checks.
    pub fn decode_session_error(&self) -> Result<SyncSessionError, DeviceSyncError> {
        self.decode_basic(DeviceSyncRecordKind::SESSION_ERROR)
    }
    fn decode_basic<T: CanonicalBody>(
        &self,
        expected: DeviceSyncRecordKind,
    ) -> Result<T, DeviceSyncError> {
        if self.schema_version != 1 {
            return Err(DeviceSyncError::UnsupportedVersion);
        }
        if self.record_kind != expected {
            return Err(DeviceSyncError::UnexpectedRecordKind {
                expected,
                actual: self.record_kind,
            });
        }
        self.decode_body(expected).map_err(DeviceSyncError::from)
    }
}

impl std::fmt::Debug for DeviceSyncRecord {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceSyncRecord")
            .field("record_kind", &self.record_kind)
            .field("schema_version", &self.schema_version)
            .field("payload_bytes", &self.payload.as_slice().len())
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for DeviceSyncBody {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceSyncBody")
            .field("control_kind", &self.control_kind)
            .field("schema_version", &self.schema_version)
            .field("payload_bytes", &self.payload.as_slice().len())
            .finish_non_exhaustive()
    }
}
