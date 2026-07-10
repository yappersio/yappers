use std::fmt;

use hub_core::ids::AccountId;
use serde::{Deserialize, Serialize};

use super::{PasswordKdfParamsV1, VaultError};

const MAGIC: &[u8; 8] = b"HUBVLT1\0";
const MAX_RECORD_BYTES: usize = 16 * 1024;
const MAX_PAYLOAD_CIPHERTEXT_BYTES: usize = 4 * 1024;
const MAX_DPAPI_BLOB_BYTES: usize = 4 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VaultRecordKindV1 {
    Root,
    Device,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VaultProtectorKindV1 {
    WindowsUserDpapi,
    PasswordArgon2id,
}

#[derive(Clone)]
pub struct VaultRecordV1 {
    pub(super) version: u16,
    pub(super) kind: VaultRecordKindV1,
    pub(super) account_id: AccountId,
    pub(super) payload_nonce: [u8; 24],
    pub(super) payload_ciphertext: Vec<u8>,
    pub(super) protector: ProtectorRecordV1,
}

#[derive(Serialize, Deserialize)]
struct VaultRecordWireV1 {
    version: u16,
    kind: VaultRecordKindV1,
    account_id: AccountId,
    payload_nonce: [u8; 24],
    payload_ciphertext: Vec<u8>,
    protector: ProtectorRecordV1,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum ProtectorRecordV1 {
    WindowsUserDpapi {
        protected_dek: Vec<u8>,
    },
    PasswordArgon2id {
        params: PasswordKdfParamsV1,
        salt: [u8; 16],
        wrap_nonce: [u8; 24],
        wrapped_dek: Vec<u8>,
    },
}

impl VaultRecordV1 {
    pub(super) const VERSION: u16 = 1;

    #[must_use]
    pub fn kind(&self) -> VaultRecordKindV1 {
        self.kind
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub fn protector_kind(&self) -> VaultProtectorKindV1 {
        self.protector.kind()
    }

    pub fn encode(&self) -> Result<Vec<u8>, VaultError> {
        self.validate()?;
        let wire = VaultRecordWireV1::from(self);
        let body = postcard::to_allocvec(&wire).map_err(|_| VaultError::InvalidRecord)?;
        let total = MAGIC
            .len()
            .checked_add(body.len())
            .ok_or(VaultError::RecordTooLarge)?;
        if total > MAX_RECORD_BYTES {
            return Err(VaultError::RecordTooLarge);
        }
        let mut encoded = Vec::with_capacity(total);
        encoded.extend_from_slice(MAGIC);
        encoded.extend_from_slice(&body);
        Ok(encoded)
    }

    pub fn decode(encoded: &[u8]) -> Result<Self, VaultError> {
        if encoded.len() > MAX_RECORD_BYTES || !encoded.starts_with(MAGIC) {
            return Err(VaultError::InvalidRecord);
        }
        let body = &encoded[MAGIC.len()..];
        let (wire, trailing) = postcard::take_from_bytes::<VaultRecordWireV1>(body)
            .map_err(|_| VaultError::InvalidRecord)?;
        if !trailing.is_empty() {
            return Err(VaultError::InvalidRecord);
        }
        let canonical = postcard::to_allocvec(&wire).map_err(|_| VaultError::InvalidRecord)?;
        if canonical.as_slice() != body {
            return Err(VaultError::InvalidRecord);
        }
        let record = Self::from(wire);
        record.validate()?;
        Ok(record)
    }

    pub(super) fn validate(&self) -> Result<(), VaultError> {
        if self.version != Self::VERSION
            || !(16..=MAX_PAYLOAD_CIPHERTEXT_BYTES).contains(&self.payload_ciphertext.len())
        {
            return Err(VaultError::InvalidRecord);
        }
        match &self.protector {
            ProtectorRecordV1::WindowsUserDpapi { protected_dek } => {
                if protected_dek.is_empty() || protected_dek.len() > MAX_DPAPI_BLOB_BYTES {
                    return Err(VaultError::InvalidRecord);
                }
            }
            ProtectorRecordV1::PasswordArgon2id {
                params,
                wrapped_dek,
                ..
            } => {
                params.validate_bounded()?;
                if wrapped_dek.len() != 48 {
                    return Err(VaultError::InvalidRecord);
                }
            }
        }
        Ok(())
    }
}

impl From<&VaultRecordV1> for VaultRecordWireV1 {
    fn from(record: &VaultRecordV1) -> Self {
        Self {
            version: record.version,
            kind: record.kind,
            account_id: record.account_id,
            payload_nonce: record.payload_nonce,
            payload_ciphertext: record.payload_ciphertext.clone(),
            protector: record.protector.clone(),
        }
    }
}

impl From<VaultRecordWireV1> for VaultRecordV1 {
    fn from(record: VaultRecordWireV1) -> Self {
        Self {
            version: record.version,
            kind: record.kind,
            account_id: record.account_id,
            payload_nonce: record.payload_nonce,
            payload_ciphertext: record.payload_ciphertext,
            protector: record.protector,
        }
    }
}

impl ProtectorRecordV1 {
    pub(super) fn kind(&self) -> VaultProtectorKindV1 {
        match self {
            Self::WindowsUserDpapi { .. } => VaultProtectorKindV1::WindowsUserDpapi,
            Self::PasswordArgon2id { .. } => VaultProtectorKindV1::PasswordArgon2id,
        }
    }
}

impl fmt::Debug for VaultRecordV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VaultRecordV1")
            .field("version", &self.version)
            .field("kind", &self.kind)
            .field("account_id", &self.account_id)
            .field("protector_kind", &self.protector_kind())
            .field("payload_ciphertext_bytes", &self.payload_ciphertext.len())
            .field("protected_material", &"[REDACTED]")
            .finish()
    }
}
