use std::fmt;

use hub_core::ids::IrohEndpointId;
use hub_crypto::{DeviceVaultSession, VaultPassword, VaultRecordKind};
use hub_net::{EndpointConfig, EndpointMode, IrohEndpoint, IrohSecretKey};
use hub_store::{LocalIdentity, StoreError, VaultAccessError, VaultKey};

use crate::HubApp;

pub struct UnlockedLocalDevice {
    identity: LocalIdentity,
    vault: DeviceVaultSession,
}

impl UnlockedLocalDevice {
    #[must_use]
    pub const fn identity(&self) -> LocalIdentity {
        self.identity
    }

    pub async fn bind(self, mode: EndpointMode) -> Result<LocalDeviceNode, LocalDeviceBindError> {
        let secret = endpoint_secret(&self.vault);
        let endpoint = EndpointConfig::new(secret, mode).bind().await?;
        let actual = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        if actual != self.identity.iroh_endpoint_id() {
            endpoint.close().await;
            return Err(LocalDeviceBindError::EndpointIdentityMismatch);
        }
        Ok(LocalDeviceNode {
            identity: self.identity,
            _vault: self.vault,
            endpoint,
        })
    }
}

impl fmt::Debug for UnlockedLocalDevice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UnlockedLocalDevice")
            .field("identity", &self.identity)
            .field("secrets", &"[REDACTED]")
            .finish()
    }
}

pub struct LocalDeviceNode {
    identity: LocalIdentity,
    _vault: DeviceVaultSession,
    endpoint: IrohEndpoint,
}

impl LocalDeviceNode {
    #[must_use]
    pub const fn identity(&self) -> LocalIdentity {
        self.identity
    }

    #[must_use]
    pub const fn endpoint(&self) -> &IrohEndpoint {
        &self.endpoint
    }

    pub async fn shutdown(self) {
        self.endpoint.close().await;
    }
}

impl fmt::Debug for LocalDeviceNode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalDeviceNode")
            .field("identity", &self.identity)
            .field("endpoint_id", &self.endpoint.id())
            .field("secrets", &"[REDACTED]")
            .finish()
    }
}

impl HubApp {
    pub fn unlock_local_device_windows(
        &self,
    ) -> Result<UnlockedLocalDevice, LocalDeviceUnlockError> {
        let identity = self.local_identity()?;
        let vault = self.store().vault().unlock_device_windows(VaultKey::new(
            identity.account_id(),
            VaultRecordKind::Device,
        ))?;
        validate_unlocked(identity, vault)
    }

    pub fn unlock_local_device_password(
        &self,
        password: &VaultPassword,
        now_ms: u64,
    ) -> Result<UnlockedLocalDevice, LocalDeviceUnlockError> {
        let identity = self.local_identity()?;
        let vault = self.store().vault().unlock_device_password(
            VaultKey::new(identity.account_id(), VaultRecordKind::Device),
            password,
            now_ms,
        )?;
        validate_unlocked(identity, vault)
    }

    fn local_identity(&self) -> Result<LocalIdentity, LocalDeviceUnlockError> {
        self.store()
            .local_identity()?
            .ok_or(LocalDeviceUnlockError::AccountNotInitialized)
    }
}

fn validate_unlocked(
    identity: LocalIdentity,
    vault: DeviceVaultSession,
) -> Result<UnlockedLocalDevice, LocalDeviceUnlockError> {
    if vault.device().device_id() != identity.device_id()
        || vault.device().generation() != identity.device_generation()
    {
        return Err(LocalDeviceUnlockError::DeviceIdentityMismatch);
    }
    let endpoint = endpoint_secret(&vault).public();
    if IrohEndpointId::from_bytes(*endpoint.as_bytes()) != identity.iroh_endpoint_id() {
        return Err(LocalDeviceUnlockError::EndpointIdentityMismatch);
    }
    Ok(UnlockedLocalDevice { identity, vault })
}

fn endpoint_secret(vault: &DeviceVaultSession) -> IrohSecretKey {
    let bytes = vault.iroh_endpoint_secret().to_bytes();
    IrohSecretKey::from_bytes(&bytes)
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDeviceUnlockError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("unlocked device key does not match the durable local identity")]
    DeviceIdentityMismatch,
    #[error("unlocked Iroh endpoint key does not match the durable local identity")]
    EndpointIdentityMismatch,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Vault(#[from] VaultAccessError),
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDeviceBindError {
    #[error("bound Iroh endpoint does not match the unlocked local identity")]
    EndpointIdentityMismatch,
    #[error(transparent)]
    Bind(#[from] hub_net::EndpointBindError),
}

#[cfg(test)]
mod tests;
