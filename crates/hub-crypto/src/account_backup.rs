//! Encrypted export primitive. Only an unlocked root-vault session seals/opens.
//! Decrypted bytes are not a verified snapshot or permission to install state.
use hub_core::{
    account_backup::{
        ACCOUNT_BACKUP_AAD_DOMAIN, ACCOUNT_BACKUP_SIGNATURE_DOMAIN, ACCOUNT_BACKUP_TAG_BYTES,
        ACCOUNT_BACKUP_XCHACHA20_POLY1305, AccountBackupEnvelope, AccountBackupFormatError,
        AccountBackupMetadata, AccountBackupUnsigned, AccountBackupVersion,
        account_backup_encoded_len, decode_account_backup, encode_account_backup,
    },
    account_backup_buddy::{
        BACKUP_RETRIEVE_SIGNATURE_DOMAIN, BACKUP_TRUST_SIGNATURE_DOMAIN, BackupRetrieveUnsigned,
        BackupTrustUnsigned, SignedBackupRetrieve, SignedBackupTrust,
    },
    codec::encode_canonical_body,
    ids::{AccountId, IrohEndpointId},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
use zeroize::Zeroizing;

use crate::{CryptoError, EntropySource, RootVaultSession};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AccountBackupCryptoError {
    #[error(transparent)]
    Format(#[from] AccountBackupFormatError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error("account backup owner does not match")]
    OwnerMismatch,
}

pub(crate) fn account_backup_signing_bytes(
    unsigned: &AccountBackupUnsigned,
) -> Result<Vec<u8>, CryptoError> {
    let bytes = encode_canonical_body(unsigned).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut transcript = ACCOUNT_BACKUP_SIGNATURE_DOMAIN.to_vec();
    transcript.extend_from_slice(&bytes);
    Ok(transcript)
}

pub(crate) fn backup_trust_signing_bytes(
    unsigned: &BackupTrustUnsigned,
) -> Result<Vec<u8>, CryptoError> {
    let bytes = encode_canonical_body(unsigned).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut transcript = BACKUP_TRUST_SIGNATURE_DOMAIN.to_vec();
    transcript.extend_from_slice(&bytes);
    Ok(transcript)
}

pub(crate) fn backup_retrieve_signing_bytes(
    unsigned: &BackupRetrieveUnsigned,
) -> Result<Vec<u8>, CryptoError> {
    let bytes = encode_canonical_body(unsigned).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut transcript = BACKUP_RETRIEVE_SIGNATURE_DOMAIN.to_vec();
    transcript.extend_from_slice(&bytes);
    Ok(transcript)
}

/// The grantor's root signed this trust statement. Grants no permission by itself: trust is
/// mutual only while the opposite standing statement grants it too.
pub fn verify_backup_trust(trust: &SignedBackupTrust) -> Result<(), CryptoError> {
    trust
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let transcript = backup_trust_signing_bytes(&trust.unsigned)?;
    crate::provider::verify_strict(
        Ed25519PublicKey::from_bytes(*trust.unsigned.grantor.as_bytes()),
        &transcript,
        trust.root_signature,
    )
}

/// The owner's root signed this retrieve request for `authenticated_claimant`, the endpoint
/// the request actually arrived from, addressed to the `holder` endpoint that received it.
pub fn verify_backup_retrieve(
    request: &SignedBackupRetrieve,
    authenticated_claimant: IrohEndpointId,
    holder: IrohEndpointId,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if request.unsigned.claimant_endpoint_id != authenticated_claimant
        || request.unsigned.holder_endpoint_id != holder
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let transcript = backup_retrieve_signing_bytes(&request.unsigned)?;
    crate::provider::verify_strict(
        Ed25519PublicKey::from_bytes(*request.unsigned.owner.as_bytes()),
        &transcript,
        request.root_signature,
    )
}

fn account_backup_aad(metadata: &AccountBackupMetadata) -> Result<Vec<u8>, CryptoError> {
    let bytes = encode_canonical_body(metadata).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut aad = ACCOUNT_BACKUP_AAD_DOMAIN.to_vec();
    aad.extend_from_slice(&bytes);
    Ok(aad)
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
    let transcript = account_backup_signing_bytes(&parts.envelope.unsigned)?;
    crate::provider::verify_strict(
        Ed25519PublicKey::from_bytes(*expected_owner.as_bytes()),
        &transcript,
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
        let ciphertext_len = plaintext
            .len()
            .checked_add(ACCOUNT_BACKUP_TAG_BYTES)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(AccountBackupFormatError::TooLarge)?;
        let mut unsigned = AccountBackupUnsigned {
            ext: Default::default(),
            metadata: AccountBackupMetadata {
                version: WireVersion::new(),
                owner: self.root().account_id(),
                backup_version,
                payload_schema,
                aead: ACCOUNT_BACKUP_XCHACHA20_POLY1305,
                nonce: [0; 24],
                ciphertext_len,
            },
            ciphertext_hash: [0; 32],
        };
        // Fixed arrays have identical encoded sizes for all nonce/hash/signature
        // bytes. This measures the exact eventual file before large allocation.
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
            crate::provider::seal_payload(&key, &unsigned.metadata.nonce, plaintext, &aad)?;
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
        Ok(Zeroizing::new(crate::provider::open_payload(
            &key,
            &metadata.nonce,
            verified.ciphertext,
            &aad,
        )?))
    }
}
