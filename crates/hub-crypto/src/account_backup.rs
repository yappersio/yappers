//! Encrypted export primitive. Only an unlocked root-vault session seals/opens.
//! Decrypted bytes are not a verified snapshot or permission to install state.
use hub_core::{
    account_backup::{
        ACCOUNT_BACKUP_AAD_DOMAIN, ACCOUNT_BACKUP_TAG_BYTES, ACCOUNT_BACKUP_XCHACHA20_POLY1305,
        AccountBackupEnvelope, AccountBackupFormatError, AccountBackupMetadata,
        AccountBackupUnsigned, AccountBackupVersion, account_backup_encoded_len,
        decode_account_backup, encode_account_backup,
    },
    account_backup_buddy::{SignedBackupRetrieve, SignedBackupTrust},
    codec::encode_canonical_body,
    ids::{AccountId, IrohEndpointId},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
use zeroize::{Zeroize, Zeroizing};

use crate::{CryptoError, EntropySource, RootVaultSession};

/// The plaintext is framed with its exact length and zero-padded to this
/// bucket (SEC-8), so a small account's backup is as long as any other
/// account's in the same bucket and the encrypted file does not count its
/// friends, Spaces or blocks.
pub const ACCOUNT_BACKUP_PAD_BUCKET_BYTES: usize = 64 * 1024;
/// The framed plaintext's leading big-endian `u32`: the real payload length.
pub(crate) const PAD_HEADER_BYTES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AccountBackupCryptoError {
    #[error(transparent)]
    Format(#[from] AccountBackupFormatError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error("account backup owner does not match")]
    OwnerMismatch,
}

/// The grantor's root signed this trust statement. Grants no permission by itself: trust is
/// mutual only while the opposite standing statement grants it too.
pub fn verify_backup_trust(trust: &SignedBackupTrust) -> Result<(), CryptoError> {
    trust
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    crate::signing::verify_canonical(
        Ed25519PublicKey::from_bytes(*trust.unsigned.grantor.as_bytes()),
        hub_core::domains::SignatureDomain::BackupTrust,
        &trust.unsigned,
        trust.root_signature,
    )
}

/// The owner's root signed this retrieve request for `authenticated_claimant`, the endpoint
/// the request actually arrived from, addressed to the `holder` endpoint that received it.
pub fn verify_backup_retrieve(
    request: &SignedBackupRetrieve,
    authenticated_claimant: IrohEndpointId,
    holder: IrohEndpointId,
    now_ms: u64,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let expires = request
        .unsigned
        .ext
        .expires_at_ms
        .ok_or(CryptoError::InvalidProtocolBody)?;
    let skew = hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    if expires.saturating_add(skew) <= now_ms
        || expires
            > now_ms
                .saturating_add(hub_core::account_backup_buddy::BACKUP_RETRIEVE_WINDOW_MS + skew)
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    if request.unsigned.claimant_endpoint_id != authenticated_claimant
        || request.unsigned.holder_endpoint_id != holder
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    crate::signing::verify_canonical(
        Ed25519PublicKey::from_bytes(*request.unsigned.owner.as_bytes()),
        hub_core::domains::SignatureDomain::BackupRetrieve,
        &request.unsigned,
        request.root_signature,
    )
}

fn account_backup_aad(metadata: &AccountBackupMetadata) -> Result<Vec<u8>, CryptoError> {
    let bytes = encode_canonical_body(metadata).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut aad = ACCOUNT_BACKUP_AAD_DOMAIN.to_vec();
    aad.extend_from_slice(&bytes);
    Ok(aad)
}

/// `plaintext` behind its exact length and zero-filled to the next bucket;
/// `bucket = false` frames it exactly, for a payload whose padded size would
/// pass the file bound.
fn framed_plaintext(
    plaintext: &[u8],
    bucket: bool,
) -> Result<Zeroizing<Vec<u8>>, AccountBackupCryptoError> {
    let length = u32::try_from(plaintext.len()).map_err(|_| AccountBackupFormatError::TooLarge)?;
    let unpadded = PAD_HEADER_BYTES
        .checked_add(plaintext.len())
        .ok_or(AccountBackupFormatError::TooLarge)?;
    let padded = if bucket {
        let bucket_size = unpadded.div_ceil(ACCOUNT_BACKUP_PAD_BUCKET_BYTES);
        bucket_size
            .checked_mul(ACCOUNT_BACKUP_PAD_BUCKET_BYTES)
            .ok_or(AccountBackupFormatError::TooLarge)?
    } else {
        unpadded
    };
    let mut framed = Zeroizing::new(vec![0_u8; padded.max(unpadded)]);
    framed[..PAD_HEADER_BYTES].copy_from_slice(&length.to_be_bytes());
    framed[PAD_HEADER_BYTES..unpadded].copy_from_slice(plaintext);
    Ok(framed)
}

/// The real payload from a framed plaintext (SEC-8). A payload that does not
/// carry its exact length in its first four bytes is not one this build made.
fn unframe_plaintext(mut framed: Zeroizing<Vec<u8>>) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    if framed.len() < PAD_HEADER_BYTES {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let length = u32::from_be_bytes(
        framed[..PAD_HEADER_BYTES]
            .try_into()
            .map_err(|_| CryptoError::InvalidProtocolBody)?,
    ) as usize;
    let end = PAD_HEADER_BYTES
        .checked_add(length)
        .ok_or(CryptoError::InvalidProtocolBody)?;
    if end > framed.len() {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let payload = framed[PAD_HEADER_BYTES..end].to_vec();
    framed.zeroize();
    Ok(Zeroizing::new(payload))
}

/// Signature/hash verification is independent of mnemonic possession; holders
/// can use it without decrypting. This token grants no trust or read permission.
pub struct VerifiedAccountBackup<'a> {
    envelope: AccountBackupEnvelope,
    ciphertext: &'a [u8],
}

impl VerifiedAccountBackup<'_> {
    pub fn envelope(&self) -> &AccountBackupEnvelope {
        &self.envelope
    }
    pub fn ciphertext(&self) -> &[u8] {
        self.ciphertext
    }
}

pub fn verify_account_backup(
    blob: &[u8],
    expected_owner: AccountId,
) -> Result<VerifiedAccountBackup<'_>, AccountBackupCryptoError> {
    let parts = decode_account_backup(blob)?;
    if parts.envelope.unsigned.metadata.owner != expected_owner {
        return Err(AccountBackupCryptoError::OwnerMismatch);
    }
    crate::signing::verify_canonical(
        Ed25519PublicKey::from_bytes(*expected_owner.as_bytes()),
        hub_core::domains::SignatureDomain::AccountBackup,
        &parts.envelope.unsigned,
        parts.envelope.root_signature,
    )?;
    if blake3::hash(parts.ciphertext).as_bytes() != &parts.envelope.unsigned.ciphertext_hash {
        return Err(CryptoError::InvalidProtocolBody.into());
    }
    Ok(VerifiedAccountBackup {
        envelope: parts.envelope,
        ciphertext: parts.ciphertext,
    })
}

impl RootVaultSession {
    /// The caller supplies a durably reserved monotonic version and serialized
    /// snapshot schema. App later validates/assembles all required original carry.
    /// No DeviceVaultSession equivalent exists.
    ///
    /// ```compile_fail
    /// use hub_crypto::{DeviceVaultSession, OsEntropy};
    /// use hub_core::{account_backup::AccountBackupVersion, ids::DeviceId};
    /// fn paired(session: &DeviceVaultSession) {
    ///     let version = AccountBackupVersion {
    ///         counter: 1, author_device_id: DeviceId::from_bytes([1; 32]),
    ///     };
    ///     session.seal_account_backup(version, 1, b"state", &mut OsEntropy);
    /// }
    /// ```
    pub fn seal_account_backup(
        &self,
        backup_version: AccountBackupVersion,
        payload_schema: u32,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
    ) -> Result<Vec<u8>, AccountBackupCryptoError> {
        self.seal_account_backup_with(
            backup_version,
            payload_schema,
            plaintext,
            hub_core::account_backup::AccountBackupExt::default(),
            entropy,
        )
    }

    /// [`Self::seal_account_backup`] with the root-signed lineage `ext` (sealer generation,
    /// the version it builds on, a fresh start).
    pub fn seal_account_backup_with(
        &self,
        backup_version: AccountBackupVersion,
        payload_schema: u32,
        plaintext: &[u8],
        ext: hub_core::account_backup::AccountBackupExt,
        entropy: &mut impl EntropySource,
    ) -> Result<Vec<u8>, AccountBackupCryptoError> {
        let owner = self.root().account_id();
        let build = |framed_len: usize,
                     ext: hub_core::account_backup::AccountBackupExt|
         -> Result<AccountBackupUnsigned, AccountBackupCryptoError> {
            let ciphertext_len = framed_len
                .checked_add(ACCOUNT_BACKUP_TAG_BYTES)
                .and_then(|n| u32::try_from(n).ok())
                .ok_or(AccountBackupFormatError::TooLarge)?;
            Ok(AccountBackupUnsigned {
                ext,
                metadata: AccountBackupMetadata {
                    version: WireVersion::new(),
                    owner,
                    backup_version,
                    payload_schema,
                    aead: ACCOUNT_BACKUP_XCHACHA20_POLY1305,
                    nonce: [0; 24],
                    ciphertext_len,
                },
                ciphertext_hash: [0; 32],
            })
        };
        let mut framed = framed_plaintext(plaintext, true)?;
        let mut unsigned = build(framed.len(), ext.clone())?;
        // Fixed arrays have identical encoded sizes for all nonce/hash/signature
        // bytes. This measures the exact eventual file before large allocation.
        // A payload near the file ceiling is framed exactly instead of padded,
        // so the bound still lets a full account export.
        if account_backup_encoded_len(&AccountBackupEnvelope {
            unsigned: unsigned.clone(),
            root_signature: Ed25519Signature::from_bytes([0; 64]),
        })
        .is_err()
        {
            framed = framed_plaintext(plaintext, false)?;
            unsigned = build(framed.len(), ext)?;
        }
        account_backup_encoded_len(&AccountBackupEnvelope {
            unsigned: unsigned.clone(),
            root_signature: Ed25519Signature::from_bytes([0; 64]),
        })?;
        entropy
            .fill(&mut unsigned.metadata.nonce)
            .map_err(CryptoError::from)?;
        let key = self.account_backup_key()?;
        let aad = account_backup_aad(&unsigned.metadata)?;
        let ciphertext =
            crate::provider::seal_payload(&key, &unsigned.metadata.nonce, &framed, &aad)?;
        unsigned.ciphertext_hash = *blake3::hash(&ciphertext).as_bytes();
        let envelope = self.root().sign_account_backup(unsigned)?;
        Ok(encode_account_backup(&envelope, &ciphertext)?)
    }

    /// The expected owner is this unlocked root. Successful AEAD opening returns
    /// zeroizing opaque bytes, not accepted account or relationship evidence.
    pub fn open_account_backup(
        &self,
        blob: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, AccountBackupCryptoError> {
        let verified = verify_account_backup(blob, self.root().account_id())?;
        let metadata = &verified.envelope.unsigned.metadata;
        let key = self.account_backup_key()?;
        let aad = account_backup_aad(metadata)?;
        let framed = Zeroizing::new(crate::provider::open_payload(
            &key,
            &metadata.nonce,
            verified.ciphertext,
            &aad,
        )?);
        Ok(unframe_plaintext(framed)?)
    }
}
