use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec, LimitError},
    codec::{
        CanonicalBodyV2, CanonicalShapeError, CanonicalWireErrorV2, WireBodyV2,
        decode_canonical_body_v2, encode_canonical_body_v2, private,
    },
    document_v2::SyncDocumentDescriptorV2,
    governance::{ScopeIdBodyV1, derive_scope_id},
    ids::{AccountId, DeviceId, DocumentId, ManifestId},
    limits::{
        AUTOMERGE_SYNC_MESSAGE_BYTES, CONTROL_PAYLOAD_BYTES, DEVICE_SYNC_BODY_BYTES,
        DEVICE_SYNC_RECORD_PAYLOAD_BYTES, DOCUMENT_SYNC_HEADS, ERROR_DETAIL_BYTES,
        SYNC_SESSION_DURATION_MS, SYNC_SESSION_OPERATIONS_CHANGES, SYNC_SESSION_TRANSFERRED_BYTES,
    },
    message::MessageTypeV2,
    wire::{DeviceSyncCarrierKind, DeviceSyncErrorCode, DeviceSyncRecordKind, WireVersionV1},
};

pub type SyncHeads = BoundedVec<[u8; 32], DOCUMENT_SYNC_HEADS>;
pub type DeviceSyncRecordPayload = BoundedBytes<DEVICE_SYNC_RECORD_PAYLOAD_BYTES>;
pub type DeviceSyncPayload = BoundedBytes<CONTROL_PAYLOAD_BYTES>;
pub type AutomergeMessageBytes = BoundedBytes<AUTOMERGE_SYNC_MESSAGE_BYTES>;
pub type SyncErrorDetail = BoundedString<ERROR_DETAIL_BYTES>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBudget {
    pub max_message_bytes: u32,
    pub max_session_bytes: u64,
    pub max_session_changes: u32,
    pub max_session_duration_ms: u64,
}

impl SyncBudget {
    #[must_use]
    pub const fn profile_maximum() -> Self {
        Self {
            max_message_bytes: AUTOMERGE_SYNC_MESSAGE_BYTES as u32,
            max_session_bytes: SYNC_SESSION_TRANSFERRED_BYTES,
            max_session_changes: SYNC_SESSION_OPERATIONS_CHANGES as u32,
            max_session_duration_ms: SYNC_SESSION_DURATION_MS,
        }
    }

    pub fn validate(self) -> Result<(), SyncOpenShapeError> {
        let maximum = Self::profile_maximum();
        if self.max_message_bytes == 0
            || self.max_message_bytes > maximum.max_message_bytes
            || self.max_session_bytes == 0
            || self.max_session_bytes > maximum.max_session_bytes
            || self.max_session_changes == 0
            || self.max_session_changes > maximum.max_session_changes
            || self.max_session_duration_ms == 0
            || self.max_session_duration_ms > maximum.max_session_duration_ms
        {
            return Err(SyncOpenShapeError::InvalidBudget);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncOpen {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub document_id: DocumentId,
    pub document: SyncDocumentDescriptorV2,
    pub manifest_id: ManifestId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub advertised_heads: SyncHeads,
    pub budget: SyncBudget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomergeSyncMessage {
    pub version: WireVersionV1,
    pub message: AutomergeMessageBytes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSessionClose {
    pub version: WireVersionV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSessionError {
    pub version: WireVersionV1,
    pub error_code: DeviceSyncErrorCode,
    pub detail: SyncErrorDetail,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSyncRecord {
    pub version: WireVersionV1,
    pub record_kind: DeviceSyncRecordKind,
    pub schema_version: u16,
    pub payload: DeviceSyncRecordPayload,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSyncBody {
    pub version: WireVersionV1,
    pub control_kind: DeviceSyncCarrierKind,
    pub schema_version: u16,
    pub payload: DeviceSyncPayload,
}

impl SyncOpen {
    pub fn validate_shape(&self) -> Result<(), SyncOpenShapeError> {
        if self.device_generation == 0 {
            return Err(SyncOpenShapeError::ZeroDeviceGeneration);
        }
        self.budget
            .validate()
            .map_err(|_| SyncOpenShapeError::InvalidBudget)?;
        if self
            .advertised_heads
            .as_slice()
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
        {
            return Err(SyncOpenShapeError::HeadsNotSortedUnique);
        }
        if self
            .document
            .derive_document_id()
            .map_err(|_| SyncOpenShapeError::InvalidDescriptor)?
            != self.document_id
        {
            return Err(SyncOpenShapeError::InvalidDescriptor);
        }
        if let Some(account) = self.document.account_v1.as_ref() {
            let scope = derive_scope_id(&ScopeIdBodyV1::account(self.account_id))
                .map_err(|_| SyncOpenShapeError::InvalidDescriptor)?;
            if account.scope_id != scope {
                return Err(SyncOpenShapeError::InvalidDescriptor);
            }
        } else if self
            .document
            .relationship_v1
            .as_ref()
            .is_none_or(|relationship| relationship.owner_account != self.account_id)
        {
            return Err(SyncOpenShapeError::InvalidDescriptor);
        }
        Ok(())
    }
}

impl DeviceSyncRecord {
    pub fn from_sync_open(open: &SyncOpen) -> Result<Self, DeviceSyncError> {
        Self::from_body(DeviceSyncRecordKind::SYNC_OPEN, open)
    }

    pub fn from_automerge_message(message: &AutomergeSyncMessage) -> Result<Self, DeviceSyncError> {
        Self::from_body(DeviceSyncRecordKind::AUTOMERGE_MESSAGE, message)
    }

    pub fn from_session_close(close: &SyncSessionClose) -> Result<Self, DeviceSyncError> {
        Self::from_body(DeviceSyncRecordKind::SESSION_CLOSE, close)
    }

    pub fn from_session_error(error: &SyncSessionError) -> Result<Self, DeviceSyncError> {
        Self::from_body(DeviceSyncRecordKind::SESSION_ERROR, error)
    }

    pub fn decode_sync_open(&self) -> Result<SyncOpen, DeviceSyncError> {
        self.decode_body(DeviceSyncRecordKind::SYNC_OPEN)
    }

    pub fn decode_automerge_message(&self) -> Result<AutomergeSyncMessage, DeviceSyncError> {
        self.decode_body(DeviceSyncRecordKind::AUTOMERGE_MESSAGE)
    }

    pub fn decode_session_close(&self) -> Result<SyncSessionClose, DeviceSyncError> {
        self.decode_body(DeviceSyncRecordKind::SESSION_CLOSE)
    }

    pub fn decode_session_error(&self) -> Result<SyncSessionError, DeviceSyncError> {
        self.decode_body(DeviceSyncRecordKind::SESSION_ERROR)
    }

    fn from_body<T: CanonicalBodyV2>(
        record_kind: DeviceSyncRecordKind,
        body: &T,
    ) -> Result<Self, DeviceSyncError> {
        Ok(Self {
            version: WireVersionV1::new(),
            record_kind,
            schema_version: 1,
            payload: DeviceSyncRecordPayload::new(encode_canonical_body_v2(body)?)?,
        })
    }

    fn decode_body<T: CanonicalBodyV2>(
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
        Ok(decode_canonical_body_v2(self.payload.as_slice())?)
    }

    pub fn validate_shape(&self) -> Result<(), DeviceSyncShapeError> {
        if self.schema_version != 1 {
            return Err(DeviceSyncShapeError::UnsupportedVersion);
        }
        let valid = match self.record_kind {
            DeviceSyncRecordKind::SYNC_OPEN => {
                decode_canonical_body_v2::<SyncOpen>(self.payload.as_slice()).is_ok()
            }
            DeviceSyncRecordKind::AUTOMERGE_MESSAGE => {
                decode_canonical_body_v2::<AutomergeSyncMessage>(self.payload.as_slice()).is_ok()
            }
            DeviceSyncRecordKind::SESSION_CLOSE => {
                decode_canonical_body_v2::<SyncSessionClose>(self.payload.as_slice()).is_ok()
            }
            DeviceSyncRecordKind::SESSION_ERROR => {
                decode_canonical_body_v2::<SyncSessionError>(self.payload.as_slice()).is_ok()
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(DeviceSyncShapeError::InvalidSelectedPayload)
        }
    }
}

impl DeviceSyncBody {
    pub fn from_record(record: &DeviceSyncRecord) -> Result<Self, DeviceSyncError> {
        Ok(Self {
            version: WireVersionV1::new(),
            control_kind: DeviceSyncCarrierKind::OPAQUE_PAYLOAD,
            schema_version: 1,
            payload: DeviceSyncPayload::new(encode_canonical_body_v2(record)?)?,
        })
    }

    pub fn decode_record(&self) -> Result<DeviceSyncRecord, DeviceSyncError> {
        self.validate_shape()
            .map_err(DeviceSyncError::InvalidShape)?;
        Ok(decode_canonical_body_v2(self.payload.as_slice())?)
    }

    pub fn validate_shape(&self) -> Result<(), DeviceSyncShapeError> {
        if self.schema_version != 1
            || decode_canonical_body_v2::<DeviceSyncRecord>(self.payload.as_slice()).is_err()
        {
            return Err(DeviceSyncShapeError::InvalidSelectedPayload);
        }
        Ok(())
    }
}

macro_rules! canonical_v2 {
    ($type:ty, $name:literal, $max:expr, $validator:expr) => {
        impl private::SealedV2 for $type {}
        impl CanonicalBodyV2 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_v2!(
    SyncOpen,
    "sync-open-v1",
    CONTROL_PAYLOAD_BYTES,
    SyncOpen::validate_shape
);
canonical_v2!(
    AutomergeSyncMessage,
    "automerge-sync-message-v1",
    DEVICE_SYNC_RECORD_PAYLOAD_BYTES,
    |_| Ok::<(), DeviceSyncShapeError>(())
);
canonical_v2!(
    SyncSessionClose,
    "sync-session-close-v1",
    DEVICE_SYNC_RECORD_PAYLOAD_BYTES,
    |_| Ok::<(), DeviceSyncShapeError>(())
);
canonical_v2!(
    SyncSessionError,
    "sync-session-error-v1",
    DEVICE_SYNC_RECORD_PAYLOAD_BYTES,
    |_| Ok::<(), DeviceSyncShapeError>(())
);
canonical_v2!(
    DeviceSyncRecord,
    "device-sync-record-v1",
    CONTROL_PAYLOAD_BYTES,
    DeviceSyncRecord::validate_shape
);
canonical_v2!(
    DeviceSyncBody,
    "device-sync-body-v1",
    DEVICE_SYNC_BODY_BYTES,
    DeviceSyncBody::validate_shape
);

impl WireBodyV2 for DeviceSyncBody {
    const MESSAGE_TYPE: MessageTypeV2 = MessageTypeV2::DeviceSync;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SyncOpenShapeError {
    #[error("sync-open device generation must be nonzero")]
    ZeroDeviceGeneration,
    #[error("sync-open document descriptor is invalid")]
    InvalidDescriptor,
    #[error("sync-open heads must be sorted and unique")]
    HeadsNotSortedUnique,
    #[error("sync-open budget is outside the supported profile")]
    InvalidBudget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeviceSyncShapeError {
    #[error("device-sync schema version is unsupported")]
    UnsupportedVersion,
    #[error("device-sync selected payload is invalid")]
    InvalidSelectedPayload,
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceSyncError {
    #[error("device-sync schema version is unsupported")]
    UnsupportedVersion,
    #[error("unexpected device-sync record kind: expected {expected:?}, got {actual:?}")]
    UnexpectedRecordKind {
        expected: DeviceSyncRecordKind,
        actual: DeviceSyncRecordKind,
    },
    #[error(transparent)]
    Canonical(#[from] CanonicalWireErrorV2),
    #[error(transparent)]
    PayloadLimit(#[from] LimitError),
    #[error("device-sync carrier shape is invalid: {0}")]
    InvalidShape(DeviceSyncShapeError),
}
