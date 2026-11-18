//! The root-derived material a device keeps in its own vault (SEC-2).
//!
//! The recovery capability/topic and the restore rendezvous secrets come
//! from the account's recovery words. They are derived while the root is
//! open anyway (account creation, restore, Enable admin, setting or changing
//! the app password) and sealed into the device vault, so a start reads them
//! without opening the root. The words and the seed are never stored here.

use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use hub_core::{
    ids::{AccountId, RecoveryTopicId},
    wire::RecoveryCapability,
};

use crate::{
    AccountMnemonic, AccountRecoveryMaterial, CryptoError, RestoreRendezvousSecrets,
    RootVaultSession,
};

/// The derived recovery material one device keeps in its device vault.
///
/// Every field is a purpose-separated derived value; none of them is the
/// seed or the words. `Debug` redacts all of it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct DeviceRecoveryMaterial {
    account: [u8; 32],
    capability: [u8; 32],
    topic_id: [u8; 32],
    locator_signing: [u8; 32],
    locator_seal: [u8; 32],
    holder_root: [u8; 32],
}

impl DeviceRecoveryMaterial {
    /// Derives the material from the already open root.
    pub fn derive(root: &RootVaultSession) -> Result<Self, CryptoError> {
        Self::from_parts(
            root.root().account_id(),
            &root.recovery_material()?,
            root.restore_rendezvous()?,
        )
    }

    /// Derives the material from the account's words, as account creation and
    /// restore do before the root vault exists.
    pub fn derive_from_mnemonic(mnemonic: &AccountMnemonic) -> Result<Self, CryptoError> {
        Self::from_parts(
            mnemonic.derive_root_signing_key()?.account_id(),
            &mnemonic.derive_recovery_material()?,
            mnemonic.derive_restore_rendezvous()?,
        )
    }

    fn from_parts(
        account_id: AccountId,
        recovery: &AccountRecoveryMaterial,
        rendezvous: RestoreRendezvousSecrets,
    ) -> Result<Self, CryptoError> {
        if rendezvous.account_id() != account_id {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let (locator_signing, locator_seal, holder_root) = rendezvous.into_secret_parts();
        Ok(Self {
            account: *account_id.as_bytes(),
            capability: *recovery.capability().as_bytes(),
            topic_id: *recovery.topic_id().as_bytes(),
            locator_signing: *locator_signing,
            locator_seal: *locator_seal,
            holder_root: *holder_root,
        })
    }

    /// The account these values belong to.
    #[must_use]
    pub fn account_id(&self) -> AccountId {
        AccountId::from_bytes(self.account)
    }

    /// The recovery capability and topic the account recovery service proves and listens on.
    #[must_use]
    pub fn recovery_material(&self) -> AccountRecoveryMaterial {
        AccountRecoveryMaterial::from_parts(
            RecoveryCapability::from_bytes(self.capability),
            RecoveryTopicId::from_bytes(self.topic_id),
        )
    }

    /// The account's restore rendezvous secrets.
    #[must_use]
    pub fn restore_rendezvous(&self) -> RestoreRendezvousSecrets {
        RestoreRendezvousSecrets::from_secret_parts(
            self.account_id(),
            self.locator_signing.into(),
            self.locator_seal.into(),
            self.holder_root.into(),
        )
    }
}

impl fmt::Debug for DeviceRecoveryMaterial {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceRecoveryMaterial")
            .field("account_id", &self.account_id())
            .field("secrets", &"[REDACTED]")
            .finish()
    }
}
