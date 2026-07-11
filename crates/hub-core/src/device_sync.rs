use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBodyV1, CanonicalShapeError, decode_canonical_body, private},
    governance::{DocumentIdBodyV1, ScopeIdBodyV1, derive_document_id, derive_scope_id},
    ids::{AccountId, DeviceId, DocumentId, ManifestId},
    limits::{
        AUTOMERGE_SYNC_MESSAGE_BYTES, CONTROL_PAYLOAD_BYTES, DEVICE_SYNC_RECORD_PAYLOAD_BYTES,
        DOCUMENT_SYNC_HEADS, ERROR_DETAIL_BYTES, SYNC_SESSION_DURATION_MS,
        SYNC_SESSION_OPERATIONS_CHANGES, SYNC_SESSION_TRANSFERRED_BYTES,
    },
    wire::{DeviceSyncErrorCodeV1, DeviceSyncRecordKindV1, DocumentKindV1, WireVersionV1},
};

pub type SyncHeadsV1 = BoundedVec<[u8; 32], DOCUMENT_SYNC_HEADS>;
pub type DeviceSyncRecordPayloadV1 = BoundedBytes<DEVICE_SYNC_RECORD_PAYLOAD_BYTES>;
pub type AutomergeMessageBytesV1 = BoundedBytes<AUTOMERGE_SYNC_MESSAGE_BYTES>;
pub type SyncErrorDetailV1 = BoundedString<ERROR_DETAIL_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSyncRecordV1 {
    pub version: WireVersionV1,
    pub record_kind: DeviceSyncRecordKindV1,
    pub schema_version: u16,
    pub payload: DeviceSyncRecordPayloadV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomergeSyncMessageV1 {
    pub version: WireVersionV1,
    pub message: AutomergeMessageBytesV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSessionCloseV1 {
    pub version: WireVersionV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSessionErrorV1 {
    pub version: WireVersionV1,
    pub error_code: DeviceSyncErrorCodeV1,
    pub detail: SyncErrorDetailV1,
}

impl DeviceSyncRecordV1 {
    pub fn validate_shape(&self) -> Result<(), DeviceSyncRecordShapeError> {
        if self.version != WireVersionV1::new() || self.schema_version != 1 {
            return Err(DeviceSyncRecordShapeError::UnsupportedVersion);
        }
        let valid = match self.record_kind {
            DeviceSyncRecordKindV1::SYNC_OPEN => {
                decode_canonical_body::<SyncOpenV1>(self.payload.as_slice()).is_ok()
            }
            DeviceSyncRecordKindV1::AUTOMERGE_MESSAGE => {
                decode_canonical_body::<AutomergeSyncMessageV1>(self.payload.as_slice()).is_ok()
            }
            DeviceSyncRecordKindV1::SESSION_CLOSE => {
                decode_canonical_body::<SyncSessionCloseV1>(self.payload.as_slice()).is_ok()
            }
            DeviceSyncRecordKindV1::SESSION_ERROR => {
                decode_canonical_body::<SyncSessionErrorV1>(self.payload.as_slice()).is_ok()
            }
            _ => false,
        };
        if !valid {
            return Err(DeviceSyncRecordShapeError::InvalidSelectedPayload);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBudgetV1 {
    pub max_message_bytes: u32,
    pub max_session_bytes: u64,
    pub max_session_changes: u32,
    pub max_session_duration_ms: u64,
}

impl SyncBudgetV1 {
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
pub struct SyncOpenV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub document_id: DocumentId,
    pub document: DocumentIdBodyV1,
    pub manifest_id: ManifestId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub advertised_heads: SyncHeadsV1,
    pub budget: SyncBudgetV1,
}

impl SyncOpenV1 {
    pub fn validate_shape(&self) -> Result<(), SyncOpenShapeError> {
        if self.version != WireVersionV1::new() {
            return Err(SyncOpenShapeError::UnsupportedVersion);
        }
        if self.device_generation == 0 {
            return Err(SyncOpenShapeError::ZeroDeviceGeneration);
        }
        self.budget.validate()?;
        if self
            .advertised_heads
            .as_slice()
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
        {
            return Err(SyncOpenShapeError::HeadsNotSortedUnique);
        }
        let account_scope = derive_scope_id(&ScopeIdBodyV1::account(self.account_id))
            .map_err(|_| SyncOpenShapeError::InvalidDescriptor)?;
        if self.document.version != WireVersionV1::new()
            || self.document.scope_id != account_scope
            || derive_document_id(&self.document)
                .map_err(|_| SyncOpenShapeError::InvalidDescriptor)?
                != self.document_id
            || !valid_partition(&self.document)
        {
            return Err(SyncOpenShapeError::InvalidDescriptor);
        }
        Ok(())
    }
}

fn valid_partition(document: &DocumentIdBodyV1) -> bool {
    if document.generation == 0 {
        return false;
    }
    if document.document_kind == DocumentKindV1::ACCOUNT_CORE {
        return document.partition == 0 && document.generation == 1;
    }
    if document.document_kind == DocumentKindV1::ACTIVITY {
        let year = document.partition / 100;
        let month = document.partition % 100;
        return document.generation == 1
            && (2000..=9999).contains(&year)
            && (1..=12).contains(&month);
    }
    true
}

impl private::Sealed for SyncOpenV1 {}

impl CanonicalBodyV1 for SyncOpenV1 {
    const BODY_NAME: &'static str = "sync-open-v1";
    const MAX_BODY_BYTES: usize = CONTROL_PAYLOAD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SyncOpenV1::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid sync-open-v1"))
    }
}

macro_rules! canonical_sync_body {
    ($type:ty, $name:literal, $max:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;
        }
    };
}

impl private::Sealed for DeviceSyncRecordV1 {}

impl CanonicalBodyV1 for DeviceSyncRecordV1 {
    const BODY_NAME: &'static str = "device-sync-record-v1";
    const MAX_BODY_BYTES: usize = CONTROL_PAYLOAD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        DeviceSyncRecordV1::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid device-sync-record-v1"))
    }
}

canonical_sync_body!(
    AutomergeSyncMessageV1,
    "automerge-sync-message-v1",
    DEVICE_SYNC_RECORD_PAYLOAD_BYTES
);
canonical_sync_body!(
    SyncSessionCloseV1,
    "sync-session-close-v1",
    DEVICE_SYNC_RECORD_PAYLOAD_BYTES
);
canonical_sync_body!(
    SyncSessionErrorV1,
    "sync-session-error-v1",
    DEVICE_SYNC_RECORD_PAYLOAD_BYTES
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SyncOpenShapeError {
    #[error("sync-open version is unsupported")]
    UnsupportedVersion,
    #[error("sync-open device generation must be nonzero")]
    ZeroDeviceGeneration,
    #[error("sync-open document descriptor is invalid")]
    InvalidDescriptor,
    #[error("sync-open heads must be sorted and unique")]
    HeadsNotSortedUnique,
    #[error("sync-open budget is outside the V1 profile")]
    InvalidBudget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeviceSyncRecordShapeError {
    #[error("device-sync record version is unsupported")]
    UnsupportedVersion,
    #[error("device-sync record payload does not match its selected kind")]
    InvalidSelectedPayload,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};

    fn sync_open() -> SyncOpenV1 {
        let account_id = AccountId::from_bytes([1; 32]);
        let document = DocumentIdBodyV1 {
            version: WireVersionV1::new(),
            scope_id: derive_scope_id(&ScopeIdBodyV1::account(account_id)).unwrap(),
            document_kind: DocumentKindV1::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        };
        SyncOpenV1 {
            version: WireVersionV1::new(),
            account_id,
            document_id: derive_document_id(&document).unwrap(),
            document,
            manifest_id: ManifestId::from_bytes([2; 32]),
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 1,
            advertised_heads: SyncHeadsV1::new(vec![[4; 32], [5; 32]]).unwrap(),
            budget: SyncBudgetV1::profile_maximum(),
        }
    }

    fn sync_open_record() -> DeviceSyncRecordV1 {
        DeviceSyncRecordV1 {
            version: WireVersionV1::new(),
            record_kind: DeviceSyncRecordKindV1::SYNC_OPEN,
            schema_version: 1,
            payload: DeviceSyncRecordPayloadV1::new(encode_canonical_body(&sync_open()).unwrap())
                .unwrap(),
        }
    }

    #[test]
    fn canonical_round_trip_preserves_open() {
        let open = sync_open();
        let bytes = encode_canonical_body(&open).unwrap();
        assert_eq!(decode_canonical_body::<SyncOpenV1>(&bytes).unwrap(), open);
    }

    #[test]
    fn record_kind_and_schema_bind_the_selected_payload() {
        let record = sync_open_record();
        let bytes = encode_canonical_body(&record).unwrap();
        assert_eq!(
            decode_canonical_body::<DeviceSyncRecordV1>(&bytes).unwrap(),
            record
        );

        let mut wrong_kind = sync_open_record();
        wrong_kind.record_kind = DeviceSyncRecordKindV1::SESSION_CLOSE;
        assert!(encode_canonical_body(&wrong_kind).is_err());

        let mut wrong_schema = sync_open_record();
        wrong_schema.schema_version = 2;
        assert!(encode_canonical_body(&wrong_schema).is_err());
    }

    #[test]
    fn descriptor_heads_and_generation_fail_closed() {
        let mut open = sync_open();
        open.device_generation = 0;
        assert_eq!(
            open.validate_shape(),
            Err(SyncOpenShapeError::ZeroDeviceGeneration)
        );

        let mut open = sync_open();
        open.document.partition = 1;
        assert_eq!(
            open.validate_shape(),
            Err(SyncOpenShapeError::InvalidDescriptor)
        );

        let mut open = sync_open();
        open.advertised_heads = SyncHeadsV1::new(vec![[5; 32], [4; 32]]).unwrap();
        assert_eq!(
            open.validate_shape(),
            Err(SyncOpenShapeError::HeadsNotSortedUnique)
        );
    }

    #[test]
    fn budget_exact_maximum_passes_and_each_overflow_fails() {
        let maximum = SyncBudgetV1::profile_maximum();
        maximum.validate().unwrap();
        for budget in [
            SyncBudgetV1 {
                max_message_bytes: 0,
                ..maximum
            },
            SyncBudgetV1 {
                max_message_bytes: maximum.max_message_bytes + 1,
                ..maximum
            },
            SyncBudgetV1 {
                max_session_bytes: maximum.max_session_bytes + 1,
                ..maximum
            },
            SyncBudgetV1 {
                max_session_changes: maximum.max_session_changes + 1,
                ..maximum
            },
            SyncBudgetV1 {
                max_session_duration_ms: maximum.max_session_duration_ms + 1,
                ..maximum
            },
        ] {
            assert_eq!(budget.validate(), Err(SyncOpenShapeError::InvalidBudget));
        }
    }

    #[test]
    fn head_count_is_bounded_before_canonical_allocation() {
        assert!(SyncHeadsV1::new(vec![[1; 32]; DOCUMENT_SYNC_HEADS + 1]).is_err());
    }
}
