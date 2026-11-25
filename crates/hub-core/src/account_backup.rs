//! Root-signed encrypted account export vocabulary (P-ACCOUNT-BACKUP).
//!
//! The file itself has no network message identifier; backup buddies carry it whole in
//! `account_backup_buddy` chunk frames. Snapshot schema ownership and verified adoption
//! remain with App.
use serde::{Deserialize, Serialize};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, decode_canonical_body,
        encode_canonical_body, private,
    },
    ids::{AccountId, DeviceId},
    wire::{Ed25519Signature, WireVersion},
};

/// An encrypted account backup file, header and envelope included, is at most 16 MiB: sized so
/// the recovery list of a full friend list (about 360 bytes a friend: contact, two route hints,
/// last known name and backup-buddy statement) fits beside the fixed allocations of signed
/// carry. A file is as large as its content; small accounts stay a few KiB.
pub const MAX_ACCOUNT_BACKUP_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_ACCOUNT_BACKUP_ENVELOPE_BYTES: usize = 512;
pub const ACCOUNT_BACKUP_HEADER_BYTES: usize = 12;
pub const ACCOUNT_BACKUP_TAG_BYTES: usize = 16;
/// The file magic before its plaintext framing version.
pub const ACCOUNT_BACKUP_FILE_MAGIC_PREFIX: &[u8; 7] = b"HUBABK\0";
/// The file framing this build writes. Version 1 was the pre-release magic's
/// last byte, so it is never accepted as this format; the old file is a typed
/// older-format answer.
pub const ACCOUNT_BACKUP_FRAMING_VERSION: u8 = 2;

pub const ACCOUNT_BACKUP_AAD_DOMAIN: &[u8] = b"hub.account-backup-aad.v1";
pub const ACCOUNT_BACKUP_XCHACHA20_POLY1305: u16 = 1;

/// Lexicographic order: counter first, then unsigned device-id bytes.
/// App must durably reserve a counter above the highest adopted counter before
/// production. This primitive neither allocates counters nor authorizes devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AccountBackupVersion {
    pub counter: u64,
    pub author_device_id: DeviceId,
}

/// Authenticated before encryption; ciphertext hash is intentionally absent to
/// avoid a circular AAD dependency. All these fields are also root-signed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountBackupMetadata {
    pub version: WireVersion,
    pub owner: AccountId,
    pub backup_version: AccountBackupVersion,
    /// Opaque schema tag allocated by the snapshot producer, not by Crypto.
    pub payload_schema: u32,
    pub aead: u16,
    pub nonce: [u8; 24],
    pub ciphertext_len: u32,
}

impl AccountBackupMetadata {
    /// A newer build's AEAD is unknown, never malformed: a backup this build cannot open.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.aead != ACCOUNT_BACKUP_XCHACHA20_POLY1305 {
            return Err(CanonicalShapeError::unknown(self.aead));
        }
        if self.payload_schema == 0
            || self.ciphertext_len < ACCOUNT_BACKUP_TAG_BYTES as u32
            || self.ciphertext_len as usize > MAX_ACCOUNT_BACKUP_BYTES
        {
            return Err(CanonicalShapeError::new("invalid account backup metadata"));
        }
        Ok(())
    }
}

crate::codec::extensions! {
    /// Root-signed lineage of a backup (#58/#59 data-loss rule, #64).
    pub struct AccountBackupExt {
        /// The sealing device's generation: with `backup_version.author_device_id` it names
        /// exactly which device sealed the copy.
        2 => author_device_generation: u32,
        /// The newest backup version the sealing device knew of when it sealed this one. A
        /// holder replaces its copy only with one that builds on it (or a `fresh_start`).
        4 => based_on: AccountBackupVersion,
        /// The owner chose to start without their earlier backup: this copy may replace one
        /// it does not build on.
        6 => fresh_start: (),
        /// A restored device sealed this copy without adopting a lineage and without the
        /// person's fresh start. It is a partial baseline: no buddy may take it, and no restore
        /// may adopt it by version alone.
        8 => restored_without_lineage: (),
    }
}

impl AccountBackupExt {
    /// Whether this copy may replace a held copy of `held` version: it builds on a version at
    /// least as new (the whole version: counter, then the sealing device), or the owner chose a
    /// fresh start. RS-2: a copy built on another device's equal counter is no descendant.
    #[must_use]
    pub fn may_replace(&self, held: AccountBackupVersion) -> bool {
        self.restored_without_lineage.is_none()
            && (self.fresh_start.is_some()
                || self.based_on.is_some_and(|based_on| based_on >= held))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountBackupUnsigned {
    pub metadata: AccountBackupMetadata,
    pub ciphertext_hash: [u8; 32],
    pub ext: AccountBackupExt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountBackupEnvelope {
    pub unsigned: AccountBackupUnsigned,
    pub root_signature: Ed25519Signature,
}

impl private::Sealed for AccountBackupMetadata {}
impl CanonicalBody for AccountBackupMetadata {
    const BODY_NAME: &'static str = "account-backup-metadata-v1";
    const MAX_BODY_BYTES: usize = MAX_ACCOUNT_BACKUP_ENVELOPE_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
    }
}
impl private::Sealed for AccountBackupUnsigned {}
impl CanonicalBody for AccountBackupUnsigned {
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "account-backup-unsigned-v1";
    const MAX_BODY_BYTES: usize = MAX_ACCOUNT_BACKUP_ENVELOPE_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.metadata.validate_shape()
    }
}
impl private::Sealed for AccountBackupEnvelope {}
impl CanonicalBody for AccountBackupEnvelope {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.unsigned)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "account-backup-envelope-v1";
    const MAX_BODY_BYTES: usize = MAX_ACCOUNT_BACKUP_ENVELOPE_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.unsigned.metadata.validate_shape()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AccountBackupFormatError {
    #[error("account backup exceeds the encoded blob limit")]
    TooLarge,
    /// A newer app wrote this backup's framing or AEAD. The data is good;
    /// updating the app opens it, and this build never rewrites it.
    #[error("account backup was written by a newer app; update the app to open it")]
    NeedsNewerApp,
    /// A pre-release build wrote this backup before the framing byte existed.
    /// It is never decoded as the current format; the account starts fresh.
    #[error("account backup uses the pre-release format; start fresh")]
    OlderFormat,
    #[error("account backup format is invalid or unsupported")]
    Invalid,
}

fn backup_shape_error(error: CanonicalShapeError) -> AccountBackupFormatError {
    if error.unknown_part().is_some() {
        AccountBackupFormatError::NeedsNewerApp
    } else {
        AccountBackupFormatError::Invalid
    }
}

/// Checks the entire file, not merely its ciphertext. Only the small canonical
/// envelope allocates here; the caller invokes this before encryption/allocation.
pub fn account_backup_encoded_len(
    envelope: &AccountBackupEnvelope,
) -> Result<usize, AccountBackupFormatError> {
    let bytes = encode_canonical_body(envelope).map_err(|_| AccountBackupFormatError::Invalid)?;
    let length = ACCOUNT_BACKUP_HEADER_BYTES
        .checked_add(bytes.len())
        .and_then(|n| n.checked_add(envelope.unsigned.metadata.ciphertext_len as usize))
        .ok_or(AccountBackupFormatError::TooLarge)?;
    if length > MAX_ACCOUNT_BACKUP_BYTES {
        return Err(AccountBackupFormatError::TooLarge);
    }
    Ok(length)
}

/// Export framing is magic, a big-endian u32 canonical envelope length, the
/// envelope, then exact ciphertext bytes. This encoder is not a verifier.
pub fn encode_account_backup(
    envelope: &AccountBackupEnvelope,
    ciphertext: &[u8],
) -> Result<Vec<u8>, AccountBackupFormatError> {
    if ciphertext.len() != envelope.unsigned.metadata.ciphertext_len as usize {
        return Err(AccountBackupFormatError::Invalid);
    }
    let length = account_backup_encoded_len(envelope)?;
    let encoded = encode_canonical_body(envelope).map_err(|_| AccountBackupFormatError::Invalid)?;
    let mut blob = Vec::with_capacity(length);
    blob.extend_from_slice(ACCOUNT_BACKUP_FILE_MAGIC_PREFIX);
    blob.push(ACCOUNT_BACKUP_FRAMING_VERSION);
    blob.extend_from_slice(&(encoded.len() as u32).to_be_bytes());
    blob.extend_from_slice(&encoded);
    blob.extend_from_slice(ciphertext);
    Ok(blob)
}

/// Structurally admitted, still UNVERIFIED public metadata and borrowed bytes.
pub struct AccountBackupParts<'a> {
    pub envelope: AccountBackupEnvelope,
    pub ciphertext: &'a [u8],
}

pub fn decode_account_backup(
    blob: &[u8],
) -> Result<AccountBackupParts<'_>, AccountBackupFormatError> {
    if blob.len() > MAX_ACCOUNT_BACKUP_BYTES {
        return Err(AccountBackupFormatError::TooLarge);
    }
    if blob.len() < ACCOUNT_BACKUP_HEADER_BYTES || &blob[..7] != ACCOUNT_BACKUP_FILE_MAGIC_PREFIX {
        return Err(AccountBackupFormatError::Invalid);
    }
    let framing = blob[7];
    if framing > ACCOUNT_BACKUP_FRAMING_VERSION {
        return Err(AccountBackupFormatError::NeedsNewerApp);
    }
    if framing == 1 {
        return Err(AccountBackupFormatError::OlderFormat);
    }
    if framing != ACCOUNT_BACKUP_FRAMING_VERSION {
        return Err(AccountBackupFormatError::Invalid);
    }
    let envelope_len = u32::from_be_bytes(
        blob[8..12]
            .try_into()
            .map_err(|_| AccountBackupFormatError::Invalid)?,
    ) as usize;
    if envelope_len == 0 || envelope_len > MAX_ACCOUNT_BACKUP_ENVELOPE_BYTES {
        return Err(AccountBackupFormatError::Invalid);
    }
    let end = ACCOUNT_BACKUP_HEADER_BYTES
        .checked_add(envelope_len)
        .ok_or(AccountBackupFormatError::Invalid)?;
    let encoded = blob
        .get(ACCOUNT_BACKUP_HEADER_BYTES..end)
        .ok_or(AccountBackupFormatError::Invalid)?;
    let envelope: AccountBackupEnvelope = match decode_canonical_body(encoded) {
        Ok(envelope) => envelope,
        Err(CanonicalWireError::Unknown(_)) => {
            return Err(AccountBackupFormatError::NeedsNewerApp);
        }
        Err(_) => return Err(AccountBackupFormatError::Invalid),
    };
    // Explicitly validate even if a generic decoder changes its shape policy.
    envelope
        .unsigned
        .metadata
        .validate_shape()
        .map_err(backup_shape_error)?;
    if account_backup_encoded_len(&envelope)? != blob.len() {
        return Err(AccountBackupFormatError::Invalid);
    }
    let ciphertext = blob.get(end..).ok_or(AccountBackupFormatError::Invalid)?;
    Ok(AccountBackupParts {
        envelope,
        ciphertext,
    })
}
