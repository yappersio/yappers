//! Existing own-account document sync primitives and the single current open record carrier.

mod current;
pub use current::{DeviceSyncBody, DeviceSyncCarrierKind, DeviceSyncRecord, DeviceSyncRecordKind};

use crate::codec::{canonical_body, extensions};
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec, LimitError},
    codec::{CanonicalShapeError, CanonicalWireError},
    document::SyncDocumentDescriptor,
    governance::{ScopeIdBody, derive_scope_id},
    ids::{AccountId, DeviceId, DocumentId, ManifestId},
    limits::{
        AUTOMERGE_SYNC_MESSAGE_BYTES, CONTROL_PAYLOAD_BYTES, DEVICE_SYNC_RECORD_PAYLOAD_BYTES,
        DOCUMENT_SYNC_HEADS, ERROR_DETAIL_BYTES, SYNC_SESSION_DURATION_MS,
        SYNC_SESSION_OPERATIONS_CHANGES, SYNC_SESSION_TRANSFERRED_BYTES,
    },
    wire::{DeviceSyncErrorCode, WireVersion},
};

/// The Automerge sync/change format this build speaks. A bump changes the
/// golden vectors, so it is a wire change.
pub const AUTOMERGE_FORMAT_LEVEL: u16 = 1;

extensions! {
    /// `SyncOpen`'s capability region. Field 2 names the Automerge format
    /// level; an absent field means [`AUTOMERGE_FORMAT_LEVEL`] (level 1), and
    /// the author omits it at level 1. The field is even and so ignorable by a
    /// build that does not read it.
    pub struct SyncOpenExt {
        /// Automerge sync/change format level; absent means level 1.
        2 => automerge_format_level: u16,
    }
}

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
    pub version: WireVersion,
    pub account_id: AccountId,
    pub document_id: DocumentId,
    pub document: SyncDocumentDescriptor,
    pub manifest_id: ManifestId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub advertised_heads: SyncHeads,
    pub budget: SyncBudget,
    pub ext: SyncOpenExt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomergeSyncMessage {
    pub version: WireVersion,
    pub message: AutomergeMessageBytes,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSessionClose {
    pub version: WireVersion,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSessionError {
    pub version: WireVersion,
    pub error_code: DeviceSyncErrorCode,
    pub detail: SyncErrorDetail,
    pub ext: crate::codec::OpaqueExtensions,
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
            .map_err(|error| match error.unknown_kind() {
                Some(kind) => SyncOpenShapeError::UnknownDescriptorKind(kind),
                None => SyncOpenShapeError::InvalidDescriptor,
            })?
            != self.document_id
        {
            return Err(SyncOpenShapeError::InvalidDescriptor);
        }
        if let Some(account) = self.document.account.as_ref() {
            let scope = derive_scope_id(&ScopeIdBody::account(self.account_id))
                .map_err(|_| SyncOpenShapeError::InvalidDescriptor)?;
            if account.scope_id != scope {
                return Err(SyncOpenShapeError::InvalidDescriptor);
            }
        } else if self
            .document
            .relationship
            .as_ref()
            .is_none_or(|relationship| relationship.owner_account != self.account_id)
        {
            return Err(SyncOpenShapeError::InvalidDescriptor);
        }
        Ok(())
    }
}

canonical_body!(
    SyncOpen,
    "sync-open-v1",
    CONTROL_PAYLOAD_BYTES,
    SyncOpen::validate_shape
    => sync_open_shape_error
; ext = crate::limits::FRAME_EXTENSION_BYTES
);
canonical_body!(
    AutomergeSyncMessage,
    "automerge-sync-message-v1",
    DEVICE_SYNC_RECORD_PAYLOAD_BYTES,
    |_| Ok::<(), DeviceSyncShapeError>(())
; ext = crate::limits::FRAME_EXTENSION_BYTES
);
canonical_body!(
    SyncSessionClose,
    "sync-session-close-v1",
    DEVICE_SYNC_RECORD_PAYLOAD_BYTES,
    |_| Ok::<(), DeviceSyncShapeError>(())
; ext = crate::limits::FRAME_EXTENSION_BYTES
);
canonical_body!(
    SyncSessionError,
    "sync-session-error-v1",
    DEVICE_SYNC_RECORD_PAYLOAD_BYTES,
    |_| Ok::<(), DeviceSyncShapeError>(())
; ext = crate::limits::FRAME_EXTENSION_BYTES
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SyncOpenShapeError {
    #[error("sync-open device generation must be nonzero")]
    ZeroDeviceGeneration,
    #[error("sync-open document descriptor is invalid")]
    InvalidDescriptor,
    #[error("sync-open document descriptor kind {0} is unknown to this build")]
    UnknownDescriptorKind(u16),
    #[error("sync-open heads must be sorted and unique")]
    HeadsNotSortedUnique,
    #[error("sync-open budget is outside the supported profile")]
    InvalidBudget,
}

/// Maps an open's shape error to the codec's: an unknown descriptor kind makes the body
/// unknown, anything else malformed.
fn sync_open_shape_error(error: SyncOpenShapeError) -> CanonicalShapeError {
    match error {
        SyncOpenShapeError::UnknownDescriptorKind(kind) => CanonicalShapeError::unknown(kind),
        _ => CanonicalShapeError::new("invalid sync-open-v1"),
    }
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
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    PayloadLimit(#[from] LimitError),
    #[error("device-sync carrier shape is invalid: {0}")]
    InvalidShape(DeviceSyncShapeError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        codec::{CanonicalWireError, UnknownPart, encode_canonical_body},
        governance::DocumentIdBody,
        wire::DocumentKind,
    };

    fn open(ext: SyncOpenExt) -> SyncOpen {
        let account_id = AccountId::from_bytes([1; 32]);
        let body = DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        };
        let document = SyncDocumentDescriptor::account(body);
        SyncOpen {
            version: WireVersion::new(),
            account_id,
            document_id: document.derive_document_id().unwrap(),
            document,
            manifest_id: ManifestId::from_bytes([2; 32]),
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 1,
            advertised_heads: BoundedVec::new(Vec::new()).unwrap(),
            budget: SyncBudget::profile_maximum(),
            ext,
        }
    }

    #[test]
    fn an_absent_automerge_level_means_level_one() {
        let absent = open(SyncOpenExt::default());
        let explicit = open(SyncOpenExt {
            automerge_format_level: Some(AUTOMERGE_FORMAT_LEVEL),
            ..Default::default()
        });
        assert_eq!(
            encode_canonical_body(&explicit).unwrap().len(),
            encode_canonical_body(&absent).unwrap().len() + 4,
            "the explicit level adds its even extension entry"
        );
        let decoded = DeviceSyncRecord::from_sync_open(&absent)
            .unwrap()
            .decode_sync_open()
            .unwrap();
        assert_eq!(decoded.ext.automerge_format_level, None);
        assert_eq!(
            decoded
                .ext
                .automerge_format_level
                .unwrap_or(AUTOMERGE_FORMAT_LEVEL),
            AUTOMERGE_FORMAT_LEVEL
        );
    }

    #[test]
    fn an_open_with_an_unknown_critical_field_is_unknown() {
        let mut ext = SyncOpenExt::default();
        ext.unknown.push(4, vec![7; 5]);
        let record = DeviceSyncRecord::from_sync_open(&open(ext)).unwrap();
        let mut payload = record.payload.as_slice().to_vec();
        let entry = [4, 5, 7, 7, 7, 7, 7];
        let offset = payload
            .windows(entry.len())
            .position(|window| window == entry)
            .expect("the even extension entry is in the open payload");
        payload[offset] = 3;
        let record = DeviceSyncRecord {
            payload: BoundedBytes::new(payload).unwrap(),
            ..record
        };
        assert!(matches!(
            record.decode_sync_open(),
            Err(DeviceSyncError::Canonical(CanonicalWireError::Unknown(
                UnknownPart::CriticalField(3)
            )))
        ));
    }

    #[test]
    fn an_open_with_an_unknown_ignorable_field_decodes_and_reencodes() {
        let mut ext = SyncOpenExt::default();
        ext.unknown.push(4, vec![7; 5]);
        let expected = open(ext);
        let record = DeviceSyncRecord::from_sync_open(&expected).unwrap();
        let decoded = record.decode_sync_open().unwrap();
        assert_eq!(decoded, expected);
        assert_eq!(
            encode_canonical_body(&decoded).unwrap(),
            record.payload.as_slice()
        );
    }
}
