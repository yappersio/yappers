//! Account root signing key.

use std::fmt;

use hub_core::{
    governance::{GovernanceEnvelope, GovernanceUnsigned},
    ids::AccountId,
    manifest::{DeviceManifestCheckpoint, DeviceManifestCheckpointUnsigned},
    wire::Ed25519PublicKey,
};
use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::{
    CryptoError,
    provider::SigningSecret,
    signing::{sign, sign_root_governance},
};

pub struct RootSigningKey {
    signing_key: SigningSecret,
}

// The only field is a signing secret that zeroizes on drop (see provider.rs).
impl ZeroizeOnDrop for RootSigningKey {}

// The real field type; provider.rs proves its own ed25519 key leaf.
const _: fn() = || {
    fn zeroizes_on_drop<T: ZeroizeOnDrop>() {}
    zeroizes_on_drop::<SigningSecret>();
};

impl RootSigningKey {
    /// Crate-private mailbox transcript signing; public callers use typed mailbox issuance.
    pub(crate) fn sign_mailbox_bytes(&self, bytes: &[u8]) -> hub_core::wire::Ed25519Signature {
        self.signing_key.sign(bytes)
    }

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
        unsigned: GovernanceUnsigned,
    ) -> Result<GovernanceEnvelope, CryptoError> {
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
        hub_core::codec::CanonicalBody::validate_shape(&unsigned)
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        let signature = crate::signing::sign_canonical(
            &self.signing_key,
            hub_core::domains::SignatureDomain::AccountBackup,
            &unsigned,
        )?;
        Ok(hub_core::account_backup::AccountBackupEnvelope {
            unsigned,
            root_signature: signature,
        })
    }
    /// Signs an exact endpoint-bound friend-history read under its independent frame domain.
    pub fn sign_friend_recovery_read(
        &self,
        unsigned: hub_core::friend_recovery::RecoveryReadUnsigned,
    ) -> Result<hub_core::friend_recovery::RecoveryReadRequest, CryptoError> {
        if unsigned.account_id != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        hub_core::codec::CanonicalBody::validate_shape(&unsigned)
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        let signature = crate::signing::sign_canonical(
            &self.signing_key,
            hub_core::domains::SignatureDomain::FriendRecoveryRead,
            &unsigned,
        )?;
        Ok(hub_core::friend_recovery::RecoveryReadRequest {
            version: hub_core::wire::WireVersion::new(),
            unsigned,
            root_signature: signature,
        })
    }

    /// ADR 0063: this account's signature of a Space title record -- an
    /// ownership offer, acceptance or close it authors -- over the digest of
    /// the record's whole id body. Refused for a record another account
    /// authors.
    pub fn sign_space_title_record(
        &self,
        signed: &hub_core::room_scoped_control::SpaceTitleRecordSigned,
    ) -> Result<hub_core::wire::Ed25519Signature, CryptoError> {
        if signed.author_account_id != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_canonical(
            &self.signing_key,
            hub_core::domains::SignatureDomain::SpaceTitleRecord,
            signed,
        )
    }

    /// P-ACCOUNT-BACKUP: this account's standing trust statement about one friend.
    pub fn sign_backup_trust(
        &self,
        unsigned: hub_core::account_backup_buddy::BackupTrustUnsigned,
    ) -> Result<hub_core::account_backup_buddy::SignedBackupTrust, CryptoError> {
        if unsigned.grantor != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        hub_core::codec::CanonicalBody::validate_shape(&unsigned)
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        let signature = crate::signing::sign_canonical(
            &self.signing_key,
            hub_core::domains::SignatureDomain::BackupTrust,
            &unsigned,
        )?;
        Ok(hub_core::account_backup_buddy::SignedBackupTrust {
            version: hub_core::wire::WireVersion::new(),
            unsigned,
            root_signature: signature,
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
        hub_core::codec::CanonicalBody::validate_shape(&unsigned)
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        let signature = crate::signing::sign_canonical(
            &self.signing_key,
            hub_core::domains::SignatureDomain::BackupRetrieve,
            &unsigned,
        )?;
        Ok(hub_core::account_backup_buddy::SignedBackupRetrieve {
            version: hub_core::wire::WireVersion::new(),
            unsigned,
            root_signature: signature,
        })
    }

    /// P-ACCOUNT-BACKUP restore locators: this account's grant to one friend, so only the
    /// words -- never a device key -- hand a friend a grant.
    pub fn sign_restore_rendezvous_grant(
        &self,
        grant: hub_core::restore_locator::RestoreRendezvousGrant,
    ) -> Result<hub_core::restore_locator::SignedRestoreRendezvousGrant, CryptoError> {
        if grant.owner != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        hub_core::codec::CanonicalBody::validate_shape(&grant)
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        let signature = crate::signing::sign_canonical(
            &self.signing_key,
            hub_core::domains::SignatureDomain::RestoreRendezvousGrant,
            &grant,
        )?;
        Ok(hub_core::restore_locator::SignedRestoreRendezvousGrant {
            version: hub_core::wire::WireVersion::new(),
            grant,
            root_signature: signature,
        })
    }

    pub fn sign_manifest_checkpoint(
        &self,
        unsigned: DeviceManifestCheckpointUnsigned,
    ) -> Result<DeviceManifestCheckpoint, CryptoError> {
        if unsigned.account_id != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key, unsigned)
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
