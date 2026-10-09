//! Account root signing key.

use std::fmt;

use hub_core::{
    governance::{RootGovernanceEnvelope, RootGovernanceUnsigned},
    ids::AccountId,
    manifest::{DeviceManifestCheckpoint, DeviceManifestCheckpointUnsigned},
    wire::Ed25519PublicKey,
};
use zeroize::Zeroizing;

use crate::{
    CryptoError,
    provider::SigningSecret,
    signing::{sign_manifest_checkpoint, sign_root_governance},
};

pub struct RootSigningKey {
    signing_key: SigningSecret,
}

impl RootSigningKey {
    pub(crate) fn from_seed(seed: Zeroizing<[u8; 32]>) -> Self {
        Self {
            signing_key: SigningSecret::from_seed(seed),
        }
    }

    #[must_use]
    pub fn public_key(&self) -> Ed25519PublicKey {
        self.signing_key.public_key()
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        AccountId::from_bytes(self.public_key().into_bytes())
    }

    pub fn sign_governance(
        &self,
        unsigned: RootGovernanceUnsigned,
    ) -> Result<RootGovernanceEnvelope, CryptoError> {
        if unsigned.id_body.account_id != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_root_governance(&self.signing_key, unsigned)
    }

    /// Typed account-export signer, kept within Crypto so public production
    /// sealing remains available only through an unlocked RootVaultSession.
    pub(crate) fn sign_account_backup(
        &self,
        unsigned: hub_core::account_backup::AccountBackupUnsigned,
    ) -> Result<hub_core::account_backup::AccountBackupEnvelope, CryptoError> {
        if unsigned.metadata.owner != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let message = crate::account_backup::account_backup_signing_bytes(&unsigned)?;
        Ok(hub_core::account_backup::AccountBackupEnvelope {
            unsigned,
            root_signature: self.signing_key.sign(&message),
        })
    }
    pub fn sign_recovery_read(
        &self,
        unsigned: hub_core::mailbox_recovery::RecoveryReadUnsigned,
    ) -> Result<hub_core::mailbox_recovery::RecoveryReadRequest, CryptoError> {
        if unsigned.account_id != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let message = crate::recovery::recovery_read_signing_bytes(&unsigned)?;
        Ok(hub_core::mailbox_recovery::RecoveryReadRequest {
            version: hub_core::wire::WireVersion::new(),
            unsigned,
            root_signature: self.signing_key.sign(&message),
        })
    }

    /// P-ACCOUNT-BACKUP: this account's standing trust statement about one friend.
    pub fn sign_backup_trust(
        &self,
        unsigned: hub_core::account_backup_buddy::BackupTrustUnsigned,
    ) -> Result<hub_core::account_backup_buddy::SignedBackupTrust, CryptoError> {
        if unsigned.grantor != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let message = crate::account_backup::backup_trust_signing_bytes(&unsigned)?;
        Ok(hub_core::account_backup_buddy::SignedBackupTrust {
            version: hub_core::wire::WireVersion::new(),
            unsigned,
            root_signature: self.signing_key.sign(&message),
        })
    }

    /// P-ACCOUNT-BACKUP: a restored device's request for the copy one friend holds.
    pub fn sign_backup_retrieve(
        &self,
        unsigned: hub_core::account_backup_buddy::BackupRetrieveUnsigned,
    ) -> Result<hub_core::account_backup_buddy::SignedBackupRetrieve, CryptoError> {
        if unsigned.owner != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let message = crate::account_backup::backup_retrieve_signing_bytes(&unsigned)?;
        Ok(hub_core::account_backup_buddy::SignedBackupRetrieve {
            version: hub_core::wire::WireVersion::new(),
            unsigned,
            root_signature: self.signing_key.sign(&message),
        })
    }

    /// Builds and signs the complete BEP44 packet here. Net receives only
    /// public signed bytes, never a root seed or a general signing capability.
    pub fn sign_restore_locator_packet(
        &self,
        body: &hub_core::restore_locator::RestoreLocatorBody,
    ) -> Result<Vec<u8>, CryptoError> {
        use hub_core::restore_locator::RESTORE_LOCATOR_RECORD_NAME;
        if body.account_id != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let encoded = hub_core::codec::encode_canonical_body(body)
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        let text = data_encoding::BASE64URL_NOPAD.encode(&encoded);
        // z-base32 uses the same MSB-first bit stream as ordinary base32.
        const ALPHABET: &[u8; 32] = b"ybndrfg8ejkmcpqxot1uwisza345h769";
        let mut origin = String::new();
        let mut bits = 0u32;
        let mut remaining = 0u8;
        for byte in self.account_id().as_bytes() {
            bits = (bits << 8) | u32::from(*byte);
            remaining += 8;
            while remaining >= 5 {
                remaining -= 5;
                origin.push(ALPHABET[((bits >> remaining) & 31) as usize] as char);
            }
        }
        if remaining > 0 {
            origin.push(ALPHABET[((bits << (5 - remaining)) & 31) as usize] as char);
        }
        let mut dns = vec![0, 0, 0x80, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        for label in [RESTORE_LOCATOR_RECORD_NAME, origin.as_str()] {
            dns.push(label.len() as u8);
            dns.extend(label.as_bytes());
        }
        dns.push(0);
        dns.extend([0, 16, 0, 1]);
        dns.extend(300u32.to_be_bytes());
        let length = text.len() + text.len().div_ceil(255);
        dns.extend((length as u16).to_be_bytes());
        for chunk in text.as_bytes().chunks(255) {
            dns.push(chunk.len() as u8);
            dns.extend(chunk);
        }
        if dns.len() > 1000 {
            return Err(CryptoError::InvalidProtocolBody);
        }
        let timestamp = body
            .issued_at_ms
            .checked_mul(1000)
            .ok_or(CryptoError::InvalidProtocolBody)?;
        let mut signable = format!("3:seqi{timestamp}e1:v{}:", dns.len()).into_bytes();
        signable.extend(&dns);
        let mut packet = self.account_id().as_bytes().to_vec();
        packet.extend(self.signing_key.sign(&signable).as_bytes());
        packet.extend(timestamp.to_be_bytes());
        packet.extend(dns);
        Ok(packet)
    }

    pub fn sign_manifest_checkpoint(
        &self,
        unsigned: DeviceManifestCheckpointUnsigned,
    ) -> Result<DeviceManifestCheckpoint, CryptoError> {
        if unsigned.account_id != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_manifest_checkpoint(&self.signing_key, unsigned)
    }
}

impl fmt::Debug for RootSigningKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RootSigningKey")
            .field("account_id", &self.account_id())
            .field("secret", &"[REDACTED]")
            .finish()
    }
}
