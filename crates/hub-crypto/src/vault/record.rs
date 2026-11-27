use std::fmt;

use hub_core::ids::AccountId;
use serde::{Deserialize, Serialize};

use super::{PasswordKdfParams, VaultError};

const MAGIC: &[u8; 8] = b"HUBVLT1\0";
const MAX_RECORD_BYTES: usize = 16 * 1024;
const MAX_PAYLOAD_CIPHERTEXT_BYTES: usize = 4 * 1024;
const MAX_DPAPI_BLOB_BYTES: usize = 4 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VaultRecordKind {
    Root,
    Device,
    /// The install's data-at-rest key (see [`crate::data_at_rest`]); its record names the
    /// fixed [`super::DATA_KEY_ACCOUNT`], not an account.
    DataKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VaultProtectorKind {
    WindowsUserDpapi,
    PasswordArgon2id,
    LinuxSecretService,
    MacOsUserKeychain,
    AndroidKeystore,
}

#[derive(Clone)]
pub struct VaultRecord {
    pub(super) version: u16,
    pub(super) kind: VaultRecordKind,
    pub(super) account_id: AccountId,
    pub(super) payload_nonce: [u8; 24],
    pub(super) payload_ciphertext: Vec<u8>,
    pub(super) protector: ProtectorRecord,
}

#[derive(Serialize, Deserialize)]
struct VaultRecordWire {
    version: u16,
    kind: VaultRecordKind,
    account_id: AccountId,
    payload_nonce: [u8; 24],
    payload_ciphertext: Vec<u8>,
    protector: ProtectorRecord,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum ProtectorRecord {
    WindowsUserDpapi {
        protected_dek: Vec<u8>,
    },
    PasswordArgon2id {
        params: PasswordKdfParams,
        salt: [u8; 16],
        wrap_nonce: [u8; 24],
        wrapped_dek: Vec<u8>,
    },
    LinuxSecretService {
        credential_id: [u8; 16],
    },
    MacOsUserKeychain {
        credential_id: [u8; 16],
    },
    // Append only: persisted postcard discriminants for old protectors stay fixed.
    AndroidKeystore {
        credential_id: [u8; 32],
        wrap_nonce: [u8; 12],
        wrapped_dek: Vec<u8>,
    },
}

impl VaultRecord {
    pub(super) const VERSION: u16 = 1;

    #[must_use]
    pub fn kind(&self) -> VaultRecordKind {
        self.kind
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub fn protector_kind(&self) -> VaultProtectorKind {
        self.protector.kind()
    }

    /// Whether the OS keystore, not this record, holds the key it needs. A
    /// Windows DPAPI blob and a password seal live inside the record.
    #[must_use]
    pub fn has_external_platform_credential(&self) -> bool {
        matches!(
            self.protector_kind(),
            VaultProtectorKind::LinuxSecretService
                | VaultProtectorKind::MacOsUserKeychain
                | VaultProtectorKind::AndroidKeystore
        )
    }

    pub fn encode(&self) -> Result<Vec<u8>, VaultError> {
        self.validate()?;
        let wire = VaultRecordWire::from(self);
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
        // The version is the first field, so a newer record is named before its
        // closed protector enum is parsed: an unknown protector is good newer
        // data, not a reason to offer Start fresh.
        let (version, _) =
            postcard::take_from_bytes::<u16>(body).map_err(|_| VaultError::InvalidRecord)?;
        if version > Self::VERSION {
            return Err(VaultError::NeedsNewerApp("a vault record"));
        }
        if version != Self::VERSION {
            return Err(VaultError::InvalidRecord);
        }
        let (wire, trailing) = postcard::take_from_bytes::<VaultRecordWire>(body)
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
            ProtectorRecord::AndroidKeystore {
                credential_id,
                wrapped_dek,
                ..
            } => {
                if credential_id == &[0; 32] || wrapped_dek.len() != 48 {
                    return Err(VaultError::InvalidRecord);
                }
            }
            ProtectorRecord::WindowsUserDpapi { protected_dek } => {
                if protected_dek.is_empty() || protected_dek.len() > MAX_DPAPI_BLOB_BYTES {
                    return Err(VaultError::InvalidRecord);
                }
            }
            ProtectorRecord::PasswordArgon2id {
                params,
                wrapped_dek,
                ..
            } => {
                params.validate_bounded()?;
                if wrapped_dek.len() != 48 {
                    return Err(VaultError::InvalidRecord);
                }
            }
            ProtectorRecord::LinuxSecretService { .. }
            | ProtectorRecord::MacOsUserKeychain { .. } => {}
        }
        Ok(())
    }
}

impl From<&VaultRecord> for VaultRecordWire {
    fn from(record: &VaultRecord) -> Self {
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

impl From<VaultRecordWire> for VaultRecord {
    fn from(record: VaultRecordWire) -> Self {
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

impl ProtectorRecord {
    pub(super) fn kind(&self) -> VaultProtectorKind {
        match self {
            Self::WindowsUserDpapi { .. } => VaultProtectorKind::WindowsUserDpapi,
            Self::PasswordArgon2id { .. } => VaultProtectorKind::PasswordArgon2id,
            Self::LinuxSecretService { .. } => VaultProtectorKind::LinuxSecretService,
            Self::MacOsUserKeychain { .. } => VaultProtectorKind::MacOsUserKeychain,
            Self::AndroidKeystore { .. } => VaultProtectorKind::AndroidKeystore,
        }
    }
}

impl fmt::Debug for VaultRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VaultRecord")
            .field("version", &self.version)
            .field("kind", &self.kind)
            .field("account_id", &self.account_id)
            .field("protector_kind", &self.protector_kind())
            .field("payload_ciphertext_bytes", &self.payload_ciphertext.len())
            .field("protected_material", &"[REDACTED]")
            .finish()
    }
}
