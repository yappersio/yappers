//! Account root signing key.

use std::fmt;

use hub_core::{
    governance::{RootGovernanceEnvelopeV1, RootGovernanceUnsignedV1},
    ids::AccountId,
    manifest::{DeviceManifestCheckpointUnsignedV1, DeviceManifestCheckpointV1},
    wire::Ed25519PublicKeyV1,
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
    pub fn public_key(&self) -> Ed25519PublicKeyV1 {
        self.signing_key.public_key()
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        AccountId::from_bytes(self.public_key().into_bytes())
    }

    pub fn sign_governance(
        &self,
        unsigned: RootGovernanceUnsignedV1,
    ) -> Result<RootGovernanceEnvelopeV1, CryptoError> {
        if unsigned.id_body.account_id != self.account_id() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_root_governance(&self.signing_key, unsigned)
    }

    pub fn sign_manifest_checkpoint(
        &self,
        unsigned: DeviceManifestCheckpointUnsignedV1,
    ) -> Result<DeviceManifestCheckpointV1, CryptoError> {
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
