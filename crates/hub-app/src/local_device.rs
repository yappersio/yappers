use std::{
    fmt,
    net::{Ipv4Addr, SocketAddr},
    num::NonZeroU16,
    sync::Arc,
};

use hub_core::{
    bounded::{BoundedString, LimitError},
    ids::IrohEndpointId,
    manifest::{DirectAddresses, RelayUrls, TransportBinding, TransportBindingUnsigned},
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, DeviceVaultSession, EntropyError, OsEntropy, RootVaultSession, UnlockThrottle,
    VaultError, VaultPassword, VaultRecord, VaultRecordKind,
};
use hub_net::{EndpointConfig, EndpointMode, IrohEndpoint, IrohSecretKey};
use hub_store::{LocalIdentity, StoreError, TransportBindingSelector, VaultAccessError, VaultKey};

use crate::{HubApp, LocalAccountActivationError, SyncAuthorityStateError};

pub struct UnlockedLocalDevice {
    identity: LocalIdentity,
    vault: DeviceVaultSession,
}

impl UnlockedLocalDevice {
    #[must_use]
    pub const fn identity(&self) -> LocalIdentity {
        self.identity
    }

    #[must_use]
    pub fn signing_device(&self) -> &hub_crypto::DeviceKeyBundle {
        self.vault.device()
    }

    pub fn lock(self) {
        self.vault.lock();
    }

    pub async fn bind(self, mode: EndpointMode) -> Result<LocalDeviceNode, LocalDeviceBindError> {
        self.bind_with_local_port(mode, None).await
    }

    pub(crate) async fn bind_account_runtime(
        self,
        app: &HubApp,
        mode: EndpointMode,
    ) -> Result<LocalDeviceNode, LocalDeviceBindError> {
        let local_port = app.local_restart_port(self.identity, self.signing_device(), mode)?;
        self.bind_with_local_port(mode, local_port).await
    }

    async fn bind_with_local_port(
        self,
        mode: EndpointMode,
        local_port: Option<NonZeroU16>,
    ) -> Result<LocalDeviceNode, LocalDeviceBindError> {
        let (device, endpoint_secret) = self.vault.into_parts();
        let secret = iroh_secret(&endpoint_secret);
        let mut config = EndpointConfig::new(secret, mode);
        if let Some(port) = local_port {
            config = config.local_port(port);
        }
        let endpoint = config.bind().await?;
        let actual = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        if actual != self.identity.iroh_endpoint_id() {
            endpoint.close().await;
            return Err(LocalDeviceBindError::EndpointIdentityMismatch);
        }
        Ok(LocalDeviceNode {
            identity: self.identity,
            device: Arc::new(device),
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
    device: Arc<hub_crypto::DeviceKeyBundle>,
    endpoint: IrohEndpoint,
}

impl LocalDeviceNode {
    pub(crate) fn from_runtime_parts(
        identity: LocalIdentity,
        device: Arc<hub_crypto::DeviceKeyBundle>,
        endpoint: IrohEndpoint,
    ) -> Self {
        Self {
            identity,
            device,
            endpoint,
        }
    }

    #[must_use]
    pub const fn identity(&self) -> LocalIdentity {
        self.identity
    }

    #[must_use]
    pub const fn endpoint(&self) -> &IrohEndpoint {
        &self.endpoint
    }

    pub(crate) fn signing_device(&self) -> &hub_crypto::DeviceKeyBundle {
        &self.device
    }

    #[must_use]
    pub fn shared_signing_device(&self) -> Arc<hub_crypto::DeviceKeyBundle> {
        Arc::clone(&self.device)
    }

    pub(crate) fn into_runtime_parts(
        self,
    ) -> (
        LocalIdentity,
        Arc<hub_crypto::DeviceKeyBundle>,
        IrohEndpoint,
    ) {
        (self.identity, self.device, self.endpoint)
    }

    pub fn refresh_transport_binding(
        &self,
        app: &HubApp,
    ) -> Result<TransportBinding, LocalTransportBindingError> {
        app.refresh_local_transport_binding(self.identity, &self.endpoint, &self.device)
    }

    pub async fn shutdown(self) {
        self.endpoint.close().await;
    }
}

impl HubApp {
    fn local_restart_port(
        &self,
        identity: LocalIdentity,
        device: &hub_crypto::DeviceKeyBundle,
        mode: EndpointMode,
    ) -> Result<Option<NonZeroU16>, LocalDeviceBindError> {
        if mode != EndpointMode::LocalOnly {
            return Ok(None);
        }
        let binding = self
            .store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id: identity.account_id(),
                device_id: identity.device_id(),
                device_generation: identity.device_generation(),
            })?
            .ok_or(LocalDeviceBindError::MissingTransportBinding)?;
        hub_crypto::verify_transport_binding(device.signing_key().public_key(), &binding)?;
        if binding.unsigned.account_id != identity.account_id()
            || binding.unsigned.device_id != identity.device_id()
            || binding.unsigned.device_generation != identity.device_generation()
            || binding.unsigned.iroh_endpoint_id != identity.iroh_endpoint_id()
        {
            return Err(LocalDeviceBindError::TransportBindingIdentityMismatch);
        }
        local_ipv4_loopback_port(
            &binding.unsigned.direct_addresses,
            &binding.unsigned.relay_urls,
        )
    }

    pub(crate) fn refresh_local_transport_binding(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &hub_crypto::DeviceKeyBundle,
    ) -> Result<TransportBinding, LocalTransportBindingError> {
        let binding = self.prepare_local_transport_binding(identity, endpoint, device)?;
        self.install_transport_binding(identity.account_id(), &binding)?;
        Ok(binding)
    }

    pub(crate) fn prepare_local_transport_binding(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &hub_crypto::DeviceKeyBundle,
    ) -> Result<TransportBinding, LocalTransportBindingError> {
        if self.store().local_identity()? != Some(identity) {
            return Err(LocalTransportBindingError::LocalIdentityMismatch);
        }
        let selector = TransportBindingSelector {
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
        };
        let current = self
            .store()
            .transport_bindings()
            .get(selector)?
            .ok_or(LocalTransportBindingError::MissingBaseline)?;
        let endpoint_addr = endpoint.addr();
        if endpoint_addr.id.as_bytes() != identity.iroh_endpoint_id().as_bytes() {
            return Err(LocalTransportBindingError::EndpointIdentityMismatch);
        }
        let direct_addresses =
            bounded_addresses(endpoint_addr.ip_addrs().map(|address| address.to_string()))?;
        let relay_urls = bounded_relays(endpoint_addr.relay_urls().map(|relay| relay.to_string()))?;
        if current.unsigned.direct_addresses == direct_addresses
            && current.unsigned.relay_urls == relay_urls
        {
            return Ok(current);
        }
        let addressing_generation = current
            .unsigned
            .addressing_generation
            .checked_add(1)
            .ok_or(LocalTransportBindingError::GenerationExhausted)?;
        let binding = device.sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
            iroh_endpoint_id: identity.iroh_endpoint_id(),
            addressing_generation,
            direct_addresses,
            relay_urls,
        })?;
        Ok(binding)
    }
}

fn local_ipv4_loopback_port(
    addresses: &DirectAddresses,
    relays: &RelayUrls,
) -> Result<Option<NonZeroU16>, LocalDeviceBindError> {
    if !relays.is_empty() {
        return Err(LocalDeviceBindError::InvalidLocalTransportRoute);
    }
    let mut local_port = None;
    for address in addresses.as_slice() {
        let parsed = address
            .as_str()
            .parse::<SocketAddr>()
            .map_err(|_| LocalDeviceBindError::InvalidLocalTransportRoute)?;
        if address.as_str() != parsed.to_string() || parsed.port() == 0 {
            return Err(LocalDeviceBindError::InvalidLocalTransportRoute);
        }
        if let SocketAddr::V4(parsed) = parsed
            && parsed.ip() == &Ipv4Addr::LOCALHOST
        {
            let port = NonZeroU16::new(parsed.port()).expect("nonzero port was checked");
            if local_port.replace(port).is_some() {
                return Err(LocalDeviceBindError::InvalidLocalTransportRoute);
            }
        }
    }
    match local_port {
        Some(port) => Ok(Some(port)),
        None if addresses.is_empty() => Ok(None),
        None => Err(LocalDeviceBindError::InvalidLocalTransportRoute),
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
    pub fn has_local_root(&self, account_id: hub_core::ids::AccountId) -> Result<bool, StoreError> {
        match self
            .store()
            .vault()
            .load(VaultKey::new(account_id, VaultRecordKind::Root))
        {
            Ok(_) => Ok(true),
            Err(StoreError::VaultNotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub fn import_local_root_windows(&self, words: &str) -> Result<(), LocalRootImportError> {
        let identity = self
            .activate_local_account()?
            .ok_or(LocalRootImportError::AccountNotInitialized)?;
        if self.has_local_root(identity.account_id())? {
            return Err(LocalRootImportError::RootAlreadyAvailable);
        }

        let mnemonic = AccountMnemonic::import(words)?;
        if mnemonic.derive_root_signing_key()?.account_id() != identity.account_id() {
            return Err(LocalRootImportError::AccountMismatch);
        }
        let record = VaultRecord::seal_root_windows(&mnemonic, &mut OsEntropy)?;
        match self
            .store()
            .vault()
            .create(&record, UnlockThrottle::default())
        {
            Ok(_) => Ok(()),
            Err(StoreError::VaultAlreadyExists) => Err(LocalRootImportError::RootAlreadyAvailable),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn import_local_root_platform_user(
        &self,
        words: &str,
    ) -> Result<(), LocalRootImportError> {
        let identity = self
            .activate_local_account()?
            .ok_or(LocalRootImportError::AccountNotInitialized)?;
        if self.has_local_root(identity.account_id())? {
            return Err(LocalRootImportError::RootAlreadyAvailable);
        }

        let mnemonic = AccountMnemonic::import(words)?;
        if mnemonic.derive_root_signing_key()?.account_id() != identity.account_id() {
            return Err(LocalRootImportError::AccountMismatch);
        }
        let pending = VaultRecord::seal_root_platform_user(&mnemonic, &mut OsEntropy).await?;
        let result = self
            .store()
            .vault()
            .create(pending.record(), UnlockThrottle::default());
        match result {
            Ok(_) => {
                let _record = pending.commit();
                Ok(())
            }
            Err(error) => {
                let retained = self
                    .store()
                    .vault()
                    .contains_exact(pending.record())
                    .unwrap_or(true);
                if retained {
                    let _record = pending.commit();
                } else {
                    let _ = pending.discard().await;
                }
                match error {
                    StoreError::VaultAlreadyExists => {
                        Err(LocalRootImportError::RootAlreadyAvailable)
                    }
                    error => Err(error.into()),
                }
            }
        }
    }

    pub fn unlock_local_root_windows(&self) -> Result<RootVaultSession, LocalRootUnlockError> {
        let identity = self
            .activate_local_account()?
            .ok_or(LocalRootUnlockError::AccountNotInitialized)?;
        let root = self
            .store()
            .vault()
            .unlock_root_windows(VaultKey::new(identity.account_id(), VaultRecordKind::Root))?;
        if root.root().account_id() != identity.account_id() {
            root.lock();
            return Err(LocalRootUnlockError::RootIdentityMismatch);
        }
        Ok(root)
    }

    pub async fn unlock_local_root_platform_user(
        &self,
    ) -> Result<RootVaultSession, LocalRootUnlockError> {
        let identity = self
            .activate_local_account()?
            .ok_or(LocalRootUnlockError::AccountNotInitialized)?;
        let root = self
            .store()
            .vault()
            .unlock_root_platform_user(VaultKey::new(identity.account_id(), VaultRecordKind::Root))
            .await?;
        if root.root().account_id() != identity.account_id() {
            root.lock();
            return Err(LocalRootUnlockError::RootIdentityMismatch);
        }
        Ok(root)
    }

    pub fn unlock_local_device_windows(
        &self,
    ) -> Result<UnlockedLocalDevice, LocalDeviceUnlockError> {
        let identity = self.local_identity()?;
        let vault = self.store().vault().unlock_device_windows(VaultKey::new(
            identity.account_id(),
            VaultRecordKind::Device,
        ))?;
        let unlocked = validate_unlocked(identity, vault)?;
        self.rooms()
            .repair_local_creator_intents(unlocked.signing_device());
        Ok(unlocked)
    }

    pub async fn unlock_local_device_platform_user(
        &self,
    ) -> Result<UnlockedLocalDevice, LocalDeviceUnlockError> {
        let identity = self.local_identity()?;
        let vault = self
            .store()
            .vault()
            .unlock_device_platform_user(VaultKey::new(
                identity.account_id(),
                VaultRecordKind::Device,
            ))
            .await?;
        let unlocked = validate_unlocked(identity, vault)?;
        self.rooms()
            .repair_local_creator_intents(unlocked.signing_device());
        Ok(unlocked)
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
        let unlocked = validate_unlocked(identity, vault)?;
        self.rooms()
            .repair_local_creator_intents(unlocked.signing_device());
        Ok(unlocked)
    }

    fn local_identity(&self) -> Result<LocalIdentity, LocalDeviceUnlockError> {
        self.activate_local_account()?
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
    iroh_secret(vault.iroh_endpoint_secret())
}

pub(crate) fn iroh_secret(secret: &hub_crypto::IrohEndpointSecret) -> IrohSecretKey {
    let bytes = secret.to_bytes();
    IrohSecretKey::from_bytes(&bytes)
}

fn bounded_addresses(values: impl Iterator<Item = String>) -> Result<DirectAddresses, LimitError> {
    let mut values = values
        .map(BoundedString::new)
        .collect::<Result<Vec<_>, _>>()?;
    values.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    values.dedup_by(|left, right| left.as_str() == right.as_str());
    DirectAddresses::new(values)
}

fn bounded_relays(values: impl Iterator<Item = String>) -> Result<RelayUrls, LimitError> {
    let mut values = values
        .map(BoundedString::new)
        .collect::<Result<Vec<_>, _>>()?;
    values.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    values.dedup_by(|left, right| left.as_str() == right.as_str());
    RelayUrls::new(values)
}

#[derive(Debug, thiserror::Error)]
pub enum LocalRootUnlockError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("unlocked root key does not match the durable local identity")]
    RootIdentityMismatch,
    #[error(transparent)]
    Vault(#[from] VaultAccessError),
    #[error(transparent)]
    Activation(#[from] LocalAccountActivationError),
}

#[derive(Debug, thiserror::Error)]
pub enum LocalRootImportError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("the imported root belongs to another account")]
    AccountMismatch,
    #[error("a local root vault already exists")]
    RootAlreadyAvailable,
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Activation(#[from] LocalAccountActivationError),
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
    #[error(transparent)]
    Activation(#[from] LocalAccountActivationError),
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDeviceBindError {
    #[error("bound Iroh endpoint does not match the unlocked local identity")]
    EndpointIdentityMismatch,
    #[error("durable local transport binding is missing")]
    MissingTransportBinding,
    #[error("durable local transport binding does not match the unlocked local identity")]
    TransportBindingIdentityMismatch,
    #[error("durable local transport route is not canonical IPv4 loopback")]
    InvalidLocalTransportRoute,
    #[error(transparent)]
    Bind(#[from] hub_net::EndpointBindError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    TransportStore(#[from] hub_store::TransportBindingStoreError),
}

#[derive(Debug, thiserror::Error)]
pub enum LocalTransportBindingError {
    #[error("local node and application identity differ")]
    LocalIdentityMismatch,
    #[error("bound Iroh endpoint does not match the durable local identity")]
    EndpointIdentityMismatch,
    #[error("local transport binding baseline is missing")]
    MissingBaseline,
    #[error("local transport binding generation is exhausted")]
    GenerationExhausted,
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    TransportStore(#[from] hub_store::TransportBindingStoreError),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
}

#[cfg(test)]
mod tests;
