use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    num::NonZeroU16,
    sync::Arc,
    time::Duration,
};

use hub_core::{
    bounded::{BoundedString, LimitError},
    ids::IrohEndpointId,
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectRouteAddress, RelayUrls,
    },
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, DeviceVaultSession, EntropyError, OsEntropy, RootVaultSession, UnlockThrottle,
    VaultError, VaultPassword, VaultProtectorKind, VaultRecord, VaultRecordKind,
};
use hub_net::{EndpointConfig, EndpointMode, IrohEndpoint, IrohSecretKey, RelayChoice};
use hub_store::{DeviceRouteSelector, LocalIdentity, StoreError, VaultAccessError, VaultKey};

use crate::{HubApp, LocalAccountActivationError, ManifestAuthorityError};

const DEVICE_ROUTE_LIFETIME_MS: u64 = 600_000;

/// A restart that reuses a durable loopback port (see `local_restart_port`
/// below) races the just-shut-down endpoint's own socket release. Awaiting
/// `Endpoint::close()` (as every shutdown path here does, transitively
/// through `AccountNetworkRuntime::shutdown` -> `AccountProtocolServer::shutdown`
/// -> `HubRouter::shutdown`) only guarantees the QUIC-level close handshake
/// has completed; per iroh 1.1.0's `Endpoint::close` documentation, "the
/// underlying UDP sockets are only closed once all clones of the respective
/// Endpoint are dropped" -- a clone captured by some in-flight task can still
/// be draining at the instant `close().await` resolves. Retry the rebind a
/// few times with a short backoff instead of surfacing a transient
/// WSAEADDRINUSE/EADDRINUSE as fatal. A cold start (no persisted port) binds
/// ephemerally and never hits this race, so it gets a single attempt.
const LOCAL_PORT_REBIND_RETRY_ATTEMPTS: usize = 5;
const LOCAL_PORT_REBIND_RETRY_DELAY: Duration = Duration::from_millis(20);

pub struct UnlockedLocalDevice {
    identity: LocalIdentity,
    vault: DeviceVaultSession,
}

impl UnlockedLocalDevice {
    pub(crate) fn duplicate_vault_session(
        &self,
    ) -> Result<hub_crypto::DeviceVaultSession, hub_crypto::VaultError> {
        self.vault.duplicate()
    }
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

    /// An independent copy, for the app password's open vault (test round 1,
    /// T30), which hands one out per unlock.
    pub(crate) fn duplicate(&self) -> Result<Self, VaultError> {
        Ok(Self {
            identity: self.identity,
            vault: self.vault.duplicate()?,
        })
    }

    pub(crate) const fn vault(&self) -> &DeviceVaultSession {
        &self.vault
    }

    /// The device key bundle alone, shared, for work that signs for as long
    /// as it runs: a voice channel participation signs its heartbeats until
    /// it ends (plan slice V8). The endpoint secret is dropped.
    #[must_use]
    pub fn into_shared_signing_device(self) -> Arc<hub_crypto::DeviceKeyBundle> {
        let (device, _endpoint_secret) = self.vault.into_parts();
        Arc::new(device)
    }

    /// Binds on the default relays, as every endpoint but the account
    /// runtime's does (plan slice N1).
    pub async fn bind(self, mode: EndpointMode) -> Result<LocalDeviceNode, LocalDeviceBindError> {
        self.bind_with_local_port(mode, &RelayChoice::Default, None)
            .await
    }

    /// Binds the account runtime's endpoint on `relays` (plan slice N1).
    pub(crate) async fn bind_account_runtime(
        self,
        app: &HubApp,
        mode: EndpointMode,
        relays: &RelayChoice,
    ) -> Result<LocalDeviceNode, LocalDeviceBindError> {
        let local_port = app.local_restart_port(self.identity, mode)?;
        self.bind_with_local_port(mode, relays, local_port).await
    }

    async fn bind_with_local_port(
        self,
        mode: EndpointMode,
        relays: &RelayChoice,
        local_port: Option<NonZeroU16>,
    ) -> Result<LocalDeviceNode, LocalDeviceBindError> {
        let (device, endpoint_secret) = self.vault.into_parts();
        let secret = iroh_secret(&endpoint_secret);
        let endpoint = bind_local_endpoint(secret, mode, relays, local_port).await?;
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

/// Binds one Hub device endpoint, retrying a bounded number of times when a
/// pinned `local_port` rebind hits a transient address-in-use conflict. See
/// `LOCAL_PORT_REBIND_RETRY_ATTEMPTS` for why this race is expected and
/// bounded rather than papered over with an unbounded loop.
async fn bind_local_endpoint(
    secret: IrohSecretKey,
    mode: EndpointMode,
    relays: &RelayChoice,
    local_port: Option<NonZeroU16>,
) -> Result<IrohEndpoint, LocalDeviceBindError> {
    let attempts = if local_port.is_some() {
        LOCAL_PORT_REBIND_RETRY_ATTEMPTS
    } else {
        1
    };
    for attempt in 0..attempts {
        let mut config = EndpointConfig::new(secret.clone(), mode).relays(relays.clone());
        if let Some(port) = local_port {
            config = config.local_port(port);
        }
        match config.bind().await {
            Ok(endpoint) => return Ok(endpoint),
            Err(error) if attempt + 1 < attempts && is_transient_local_port_conflict(&error) => {
                tokio::time::sleep(LOCAL_PORT_REBIND_RETRY_DELAY).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!("bounded local endpoint rebind loop always returns on its final attempt")
}

fn is_transient_local_port_conflict(error: &hub_net::EndpointBindError) -> bool {
    matches!(
        error,
        hub_net::EndpointBindError::Sockets { source, .. }
            if source.kind() == std::io::ErrorKind::AddrInUse
    )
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

    pub fn refresh_device_route(
        &self,
        app: &HubApp,
        observed_now_ms: u64,
    ) -> Result<DeviceRouteEnvelope, LocalDeviceRouteEnvelopeError> {
        app.refresh_local_device_route(self.identity, &self.endpoint, &self.device, observed_now_ms)
    }

    pub async fn shutdown(self) {
        self.endpoint.close().await;
    }
}

impl HubApp {
    fn local_restart_port(
        &self,
        identity: LocalIdentity,
        mode: EndpointMode,
    ) -> Result<Option<NonZeroU16>, LocalDeviceBindError> {
        if mode != EndpointMode::LocalOnly {
            return Ok(None);
        }
        let selector = DeviceRouteSelector {
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
        };
        let current = self.current_manifest_authority(identity.account_id())?;
        let authority = current.governance().authority_snapshot()?;
        let selected = match self.store().device_routes().selected_for_dial(
            &authority,
            selector,
            unix_time_ms()?,
        ) {
            Ok(selected) => selected,
            Err(
                hub_store::DeviceRouteStoreError::RouteUnavailable
                | hub_store::DeviceRouteStoreError::RouteExpired { .. }
                | hub_store::DeviceRouteStoreError::RouteGenerationConflicted { .. },
            ) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if selected.endpoint_id() != identity.iroh_endpoint_id() {
            return Err(LocalDeviceBindError::DeviceRouteEnvelopeIdentityMismatch);
        }
        local_ipv4_loopback_port(
            &selected.route().unsigned.direct_addresses,
            &selected.route().unsigned.relay_urls,
        )
    }

    pub(crate) fn refresh_local_device_route(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &hub_crypto::DeviceKeyBundle,
        observed_now_ms: u64,
    ) -> Result<DeviceRouteEnvelope, LocalDeviceRouteEnvelopeError> {
        let minimum_selection_expires_at_ms = observed_now_ms
            .checked_add(1)
            .ok_or(LocalDeviceRouteEnvelopeError::ExpiryOverflow)?;
        self.refresh_local_device_route_through(
            identity,
            endpoint,
            device,
            observed_now_ms,
            minimum_selection_expires_at_ms,
        )
    }

    pub(crate) fn refresh_local_device_route_through(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &hub_crypto::DeviceKeyBundle,
        observed_now_ms: u64,
        minimum_selection_expires_at_ms: u64,
    ) -> Result<DeviceRouteEnvelope, LocalDeviceRouteEnvelopeError> {
        #[cfg(test)]
        run_before_local_device_route_operation_hook(identity.account_id());
        let _operation = self
            .local_device_route_operations
            .lock()
            .map_err(|_| LocalDeviceRouteEnvelopeError::OperationUnavailable)?;
        let route = self.prepare_local_device_route_through(
            identity,
            endpoint,
            device,
            observed_now_ms,
            minimum_selection_expires_at_ms,
        )?;
        run_after_local_device_route_prepare_hook(identity.account_id());
        let current = self.current_manifest_authority(identity.account_id())?;
        let authority = current.governance().authority_snapshot()?;
        self.store()
            .device_routes()
            .admit(&authority, &route, observed_now_ms)?;
        Ok(route)
    }

    pub(crate) fn prepare_local_device_route_through(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &hub_crypto::DeviceKeyBundle,
        observed_now_ms: u64,
        minimum_selection_expires_at_ms: u64,
    ) -> Result<DeviceRouteEnvelope, LocalDeviceRouteEnvelopeError> {
        if self.store().local_identity()? != Some(identity) {
            return Err(LocalDeviceRouteEnvelopeError::LocalIdentityMismatch);
        }
        if observed_now_ms == 0 {
            return Err(LocalDeviceRouteEnvelopeError::InvalidObservedTime);
        }
        let selector = DeviceRouteSelector {
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
        };
        let current = self.store().device_routes().state(selector)?;
        let endpoint_addr = endpoint.addr();
        if endpoint_addr.id.as_bytes() != identity.iroh_endpoint_id().as_bytes() {
            return Err(LocalDeviceRouteEnvelopeError::EndpointIdentityMismatch);
        }
        let direct_addresses = bounded_addresses(endpoint_addr.ip_addrs().copied())?;
        let relay_urls = bounded_relays(endpoint_addr.relay_urls().map(|relay| relay.to_string()))?;
        if let Some(current) = current.as_ref()
            && !current.expired()
            && current.conflict_digests().is_empty()
            && current
                .selection_expires_at_ms()
                .is_some_and(|expires_at_ms| {
                    observed_now_ms < expires_at_ms
                        && minimum_selection_expires_at_ms <= expires_at_ms
                })
            && let Some(route) = current.selected_envelope()
            && route.unsigned.direct_addresses == direct_addresses
            && route.unsigned.relay_urls == relay_urls
        {
            return Ok(route.clone());
        }
        let route_generation = current
            .as_ref()
            .map_or(0, hub_store::DeviceRouteState::maximum_generation)
            .checked_add(1)
            .ok_or(LocalDeviceRouteEnvelopeError::GenerationExhausted)?;
        let expires_at_ms = observed_now_ms
            .checked_add(DEVICE_ROUTE_LIFETIME_MS)
            .ok_or(LocalDeviceRouteEnvelopeError::ExpiryOverflow)?;
        if expires_at_ms < minimum_selection_expires_at_ms {
            return Err(LocalDeviceRouteEnvelopeError::MinimumValidityHorizonTooLong);
        }
        let route = device.sign_device_route(DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
            route_generation,
            issued_at_ms: observed_now_ms,
            expires_at_ms,
            hint_mode: route_hint_mode(&direct_addresses, &relay_urls),
            direct_addresses,
            relay_urls,
        })?;
        Ok(route)
    }
}

fn local_ipv4_loopback_port(
    addresses: &DeviceRouteDirectAddresses,
    relays: &RelayUrls,
) -> Result<Option<NonZeroU16>, LocalDeviceBindError> {
    if !relays.is_empty() {
        return Err(LocalDeviceBindError::InvalidLocalTransportRoute);
    }
    let mut local_port = None;
    for address in addresses.as_slice() {
        if let DirectRouteAddress::Ipv4 { octets, port } = address
            && Ipv4Addr::from(*octets) == Ipv4Addr::LOCALHOST
        {
            let port =
                NonZeroU16::new(*port).ok_or(LocalDeviceBindError::InvalidLocalTransportRoute)?;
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
        if let Some(root) = self.app_password_open_root(identity.account_id())? {
            return Ok(root);
        }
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

    /// With an app password set (test round 1, T30), hands out the vault the
    /// password opened, or `AppPasswordLocked` before it is entered.
    pub fn unlock_local_device_windows(
        &self,
    ) -> Result<UnlockedLocalDevice, LocalDeviceUnlockError> {
        let identity = self.local_identity()?;
        if let Some(open) = self.app_password_open_device(identity)? {
            return Ok(open);
        }
        let key = VaultKey::new(identity.account_id(), VaultRecordKind::Device);
        let vault = self
            .store()
            .vault()
            .unlock_device_windows(key)
            .map_err(|error| self.device_unlock_error(key, error))?;
        validate_unlocked(identity, vault)
    }

    /// With an app password set (test round 1, T30), hands out the vault the
    /// password opened, or `AppPasswordLocked` before it is entered.
    pub async fn unlock_local_device_platform_user(
        &self,
    ) -> Result<UnlockedLocalDevice, LocalDeviceUnlockError> {
        let identity = self.local_identity()?;
        if let Some(open) = self.app_password_open_device(identity)? {
            return Ok(open);
        }
        let key = VaultKey::new(identity.account_id(), VaultRecordKind::Device);
        let vault = self
            .store()
            .vault()
            .unlock_device_platform_user(key)
            .await
            .map_err(|error| self.device_unlock_error(key, error))?;
        validate_unlocked(identity, vault)
    }

    /// A platform unlock refused as `ProtectorMismatch` because the vault is
    /// sealed with the app password is `AppPasswordLocked`.
    fn device_unlock_error(
        &self,
        key: VaultKey,
        error: VaultAccessError,
    ) -> LocalDeviceUnlockError {
        if !matches!(
            error,
            VaultAccessError::Vault(VaultError::ProtectorMismatch)
        ) {
            return error.into();
        }
        match self.store().vault().load(key) {
            Ok(snapshot) if snapshot.protector_kind() == VaultProtectorKind::PasswordArgon2id => {
                LocalDeviceUnlockError::AppPasswordLocked
            }
            _ => error.into(),
        }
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

pub(crate) fn validate_unlocked(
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

fn bounded_addresses(
    values: impl Iterator<Item = SocketAddr>,
) -> Result<DeviceRouteDirectAddresses, LimitError> {
    let mut values = values
        .map(|address| match address.ip() {
            IpAddr::V4(ip) => DirectRouteAddress::Ipv4 {
                octets: ip.octets(),
                port: address.port(),
            },
            IpAddr::V6(ip) => DirectRouteAddress::Ipv6 {
                octets: ip.octets(),
                port: address.port(),
            },
        })
        .collect::<Vec<_>>();
    values.sort_unstable();
    values.dedup();
    DeviceRouteDirectAddresses::new(values)
}

fn bounded_relays(values: impl Iterator<Item = String>) -> Result<RelayUrls, LimitError> {
    let mut values = values
        .map(BoundedString::new)
        .collect::<Result<Vec<_>, _>>()?;
    values.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    values.dedup_by(|left, right| left.as_str() == right.as_str());
    RelayUrls::new(values)
}

fn route_hint_mode(
    direct_addresses: &DeviceRouteDirectAddresses,
    relay_urls: &RelayUrls,
) -> DeviceRouteHintMode {
    match (direct_addresses.is_empty(), relay_urls.is_empty()) {
        (true, true) => DeviceRouteHintMode::ENDPOINT_ONLY,
        (false, true) => DeviceRouteHintMode::DIRECT_ONLY,
        (true, false) => DeviceRouteHintMode::RELAY_ONLY,
        (false, false) => DeviceRouteHintMode::DIRECT_AND_RELAY,
    }
}

fn unix_time_ms() -> Result<u64, LocalDeviceBindError> {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| LocalDeviceBindError::SystemClockBeforeEpoch)?;
    u64::try_from(elapsed.as_millis()).map_err(|_| LocalDeviceBindError::SystemTimeOverflow)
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
    AppPassword(#[from] crate::AppPasswordError),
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
    /// Test round 1, T30: the device vault is sealed with the app password,
    /// which was not entered yet.
    #[error("the device vault waits for the app password")]
    AppPasswordLocked,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Vault(#[from] VaultAccessError),
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDeviceBindError {
    #[error("bound Iroh endpoint does not match the unlocked local identity")]
    EndpointIdentityMismatch,
    #[error("durable local device route does not match the unlocked local identity")]
    DeviceRouteEnvelopeIdentityMismatch,
    #[error("durable local transport route is not canonical IPv4 loopback")]
    InvalidLocalTransportRoute,
    #[error("system clock is before the Unix epoch")]
    SystemClockBeforeEpoch,
    #[error("system time does not fit protocol milliseconds")]
    SystemTimeOverflow,
    #[error(transparent)]
    Bind(#[from] hub_net::EndpointBindError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    TransportStore(#[from] hub_store::DeviceRouteStoreError),
    #[error(transparent)]
    Authority(#[from] ManifestAuthorityError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::ManifestError),
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDeviceRouteEnvelopeError {
    #[error("local device route operation lock is unavailable")]
    OperationUnavailable,
    #[error("local node and application identity differ")]
    LocalIdentityMismatch,
    #[error("bound Iroh endpoint does not match the durable local identity")]
    EndpointIdentityMismatch,
    #[error("route observation time must be nonzero")]
    InvalidObservedTime,
    #[error("local device route generation is exhausted")]
    GenerationExhausted,
    #[error("local route expiry overflowed")]
    ExpiryOverflow,
    #[error("local route minimum-validity horizon exceeds the signed route lifetime")]
    MinimumValidityHorizonTooLong,
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    TransportStore(#[from] hub_store::DeviceRouteStoreError),
    #[error(transparent)]
    Authority(#[from] ManifestAuthorityError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::ManifestError),
}

#[cfg(test)]
type AfterLocalDeviceRoutePrepareHook = Box<dyn FnOnce() + Send + 'static>;

#[cfg(test)]
type BeforeLocalDeviceRouteOperationHook = Box<dyn FnOnce() + Send + 'static>;

#[cfg(test)]
static BEFORE_LOCAL_DEVICE_ROUTE_OPERATION_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<
        std::collections::BTreeMap<hub_core::ids::AccountId, BeforeLocalDeviceRouteOperationHook>,
    >,
> = std::sync::OnceLock::new();

#[cfg(test)]
static AFTER_LOCAL_DEVICE_ROUTE_PREPARE_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<
        std::collections::BTreeMap<hub_core::ids::AccountId, AfterLocalDeviceRoutePrepareHook>,
    >,
> = std::sync::OnceLock::new();

#[cfg(test)]
fn set_before_local_device_route_operation_hook(
    account_id: hub_core::ids::AccountId,
    hook: BeforeLocalDeviceRouteOperationHook,
) {
    BEFORE_LOCAL_DEVICE_ROUTE_OPERATION_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("local device route operation hook lock")
        .insert(account_id, hook);
}

#[cfg(test)]
pub(crate) fn run_before_local_device_route_operation_hook(account_id: hub_core::ids::AccountId) {
    let hook = BEFORE_LOCAL_DEVICE_ROUTE_OPERATION_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("local device route operation hook lock")
        .remove(&account_id);
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(test)]
fn set_after_local_device_route_prepare_hook(
    account_id: hub_core::ids::AccountId,
    hook: AfterLocalDeviceRoutePrepareHook,
) {
    AFTER_LOCAL_DEVICE_ROUTE_PREPARE_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("local device route prepare hook lock")
        .insert(account_id, hook);
}

#[cfg(test)]
fn run_after_local_device_route_prepare_hook(account_id: hub_core::ids::AccountId) {
    let hook = AFTER_LOCAL_DEVICE_ROUTE_PREPARE_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("local device route prepare hook lock")
        .remove(&account_id);
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(not(test))]
fn run_after_local_device_route_prepare_hook(_account_id: hub_core::ids::AccountId) {}

#[cfg(test)]
mod tests;
