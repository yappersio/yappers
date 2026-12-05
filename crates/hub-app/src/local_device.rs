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
    AccountMnemonic, DeviceRecoveryMaterial, DeviceVaultSession, EntropyError, OsEntropy,
    RootVaultSession, UnlockThrottle, VaultError, VaultPassword, VaultProtectorKind, VaultRecord,
    VaultRecordKind,
};
use hub_net::{
    EndpointConfig, EndpointMode, IrohEndpoint, IrohEndpointAddr, IrohSecretKey, RelayChoice,
};
use hub_store::{DeviceRouteSelector, LocalIdentity, StoreError, VaultAccessError, VaultKey};

use crate::{
    AppPasswordError, HubApp, LocalAccountActivationError, ManifestAuthorityError, deadhand,
};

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

    /// The device's iroh endpoint key, for a test that binds the device's
    /// endpoint itself.
    #[cfg(test)]
    pub(crate) fn iroh_secret_key(&self) -> IrohSecretKey {
        endpoint_secret(&self.vault)
    }

    /// The device key bundle alone, shared, for work that signs for as long
    /// as it runs: a voice channel participation signs its heartbeats until
    /// it ends (plan slice V8). The endpoint secret is dropped.
    #[must_use]
    pub fn into_shared_signing_device(self) -> Arc<hub_crypto::DeviceKeyBundle> {
        let (device, _endpoint_secret) = self.vault.into_parts();
        Arc::new(device)
    }

    /// Binds on the default relays for callers without a saved relay choice.
    pub async fn bind(self, mode: EndpointMode) -> Result<LocalDeviceNode, LocalDeviceBindError> {
        self.bind_with_local_port(mode, &RelayChoice::Default, None, None)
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
        self.bind_with_local_port(
            mode,
            relays,
            local_port,
            Some(app.coarse_address_timestamps_handle()),
        )
        .await
    }

    pub(crate) async fn bind_with_local_port(
        self,
        mode: EndpointMode,
        relays: &RelayChoice,
        local_port: Option<NonZeroU16>,
        coarse_address_timestamps: Option<Arc<std::sync::atomic::AtomicBool>>,
    ) -> Result<LocalDeviceNode, LocalDeviceBindError> {
        let (device, endpoint_secret) = self.vault.into_parts();
        let secret = iroh_secret(&endpoint_secret);
        let endpoint =
            bind_local_endpoint(secret, mode, relays, local_port, coarse_address_timestamps)
                .await?;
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
    coarse_address_timestamps: Option<Arc<std::sync::atomic::AtomicBool>>,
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
        if let Some(coarse) = coarse_address_timestamps.clone() {
            config = config.coarse_address_timestamps(coarse);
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
        if endpoint.id().as_bytes() != identity.iroh_endpoint_id().as_bytes() {
            return Err(LocalDeviceRouteEnvelopeError::EndpointIdentityMismatch);
        }
        let (direct_addresses, relay_urls) = shared_route_addresses(endpoint)?;
        // CLK-A5: a route signed while the clock ran ahead is never handed out again once the
        // clock is right -- admission refuses it as issued too far in the future, here and at
        // every peer -- and neither is a selection kept past one lifetime from now: the next
        // generation is signed at the real time instead.
        if let Some(current) = current.as_ref()
            && !current.expired()
            && current.conflict_digests().is_empty()
            && current
                .selection_expires_at_ms()
                .is_some_and(|expires_at_ms| {
                    observed_now_ms < expires_at_ms
                        && minimum_selection_expires_at_ms <= expires_at_ms
                        && expires_at_ms <= observed_now_ms.saturating_add(DEVICE_ROUTE_LIFETIME_MS)
                })
            && let Some(route) = current.selected_envelope()
            && route.unsigned.issued_at_ms
                <= observed_now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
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
            ext: Default::default(),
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

    /// Makes this device an admin device by importing the account's words.
    ///
    /// The root-derived recovery material is sealed into the device vault in
    /// the same action (SEC-2). A password-sealed device needs the app
    /// password, and the new root takes the same password protector so the
    /// OS keystore never opens the words.
    pub async fn import_local_root_platform_user(
        &self,
        words: &str,
        app_password: Option<&VaultPassword>,
        now_ms: u64,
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
        let recovery = DeviceRecoveryMaterial::derive_from_mnemonic(&mnemonic)?;
        self.store_device_recovery_material(identity, &recovery, app_password, now_ms)
            .await?;
        // A password-sealed device keeps the same protector on the root it
        // gains, so the OS keystore never re-opens the words.
        let device_key = VaultKey::new(identity.account_id(), VaultRecordKind::Device);
        let password_sealed = self.store().vault().load(device_key)?.protector_kind()
            == VaultProtectorKind::PasswordArgon2id;
        let root_password = imported_root_password(password_sealed, app_password)?;
        let imported_root = seal_imported_root(&mnemonic, root_password.as_ref()).await?;
        let result = self
            .store()
            .vault()
            .create(imported_root.record(), UnlockThrottle::default());
        match result {
            Ok(_) => {
                imported_root.commit();
                let root_key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
                let root = match &root_password {
                    Some(password) => self
                        .unlock_root_password_blocking(root_key, password, now_ms)
                        .await
                        .ok(),
                    None => self.unlock_local_root_platform_user().await.ok(),
                };
                if let Some(root) = root {
                    self.issue_restore_rendezvous_grants(&root, now_ms).await;
                    root.lock();
                }
                Ok(())
            }
            Err(error) => {
                let retained = self
                    .store()
                    .vault()
                    .contains_exact(imported_root.record())
                    .unwrap_or(true);
                if retained {
                    imported_root.commit();
                } else {
                    imported_root.discard().await;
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

    /// Re-seals this device's vault with the root-derived recovery material,
    /// keeping its current protector (SEC-2). A password-sealed device needs
    /// `app_password`; the root is not involved.
    async fn store_device_recovery_material(
        &self,
        identity: LocalIdentity,
        recovery: &DeviceRecoveryMaterial,
        app_password: Option<&VaultPassword>,
        now_ms: u64,
    ) -> Result<(), LocalRootImportError> {
        let key = VaultKey::new(identity.account_id(), VaultRecordKind::Device);
        let sealed = self.store().vault().load(key)?;
        let password_protected = sealed.protector_kind() == VaultProtectorKind::PasswordArgon2id;
        let (open, replacement, published) = if password_protected {
            let password = app_password
                .ok_or(LocalRootImportError::AppPasswordRequired)?
                .clone();
            let unlocked = self
                .unlock_with_app_password(identity, password.clone(), now_ms)
                .await?;
            let session = unlocked
                .vault()
                .duplicate()?
                .with_recovery(recovery.clone());
            let sealing = session.duplicate()?;
            let account = identity.account_id();
            let sealing_password = password.clone();
            let record = crate::app_password::blocking(move || {
                sealing.seal_password(account, &sealing_password, &mut OsEntropy)
            })
            .await??;
            let open = validate_unlocked(identity, session)?;
            (open, record, None)
        } else {
            let unlocked = match self.app_password_open_device(identity)? {
                Some(device) => device,
                None => self.unlock_local_device_platform_user().await?,
            };
            let session = unlocked
                .vault()
                .duplicate()?
                .with_recovery(recovery.clone());
            let prepared = session
                .prepare_platform_user_async(identity.account_id(), &mut OsEntropy)
                .await?;
            let replacement = prepared.record().clone();
            let open = validate_unlocked(identity, session)?;
            (open, replacement, Some(prepared))
        };
        let published = match published {
            Some(prepared) => Some(prepared.publish().await?),
            None => None,
        };
        if let Err(error) = self.store().vault().replace_exact(&sealed, &replacement) {
            if let Some(published) = published {
                let _ = published.discard().await;
            }
            return Err(error.into());
        }
        if let Some(published) = published {
            let _record = published.commit();
        }
        // The open session keeps the same keys under the new sealing.
        self.replace_app_password_open(Some(open));
        Ok(())
    }

    pub fn unlock_local_root_windows(&self) -> Result<RootVaultSession, LocalRootUnlockError> {
        let identity = self
            .activate_local_account()?
            .ok_or(LocalRootUnlockError::AccountNotInitialized)?;
        if let Some(root) = self.app_password_open_root(identity.account_id())? {
            return Ok(root);
        }
        let key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
        if self.store().vault().load(key)?.protector_kind() == VaultProtectorKind::PasswordArgon2id
        {
            return Err(LocalRootUnlockError::AppPasswordRequired);
        }
        let root = self.store().vault().unlock_root_windows(key)?;
        if root.root().account_id() != identity.account_id() {
            root.lock();
            return Err(LocalRootUnlockError::RootIdentityMismatch);
        }
        Ok(root)
    }

    /// Opens the root with the OS keystore, or the copy the app password
    /// already opened. A password-sealed root that is closed requires
    /// [`Self::unlock_local_root_with_password`] instead.
    pub async fn unlock_local_root_platform_user(
        &self,
    ) -> Result<RootVaultSession, LocalRootUnlockError> {
        let identity = self
            .activate_local_account()?
            .ok_or(LocalRootUnlockError::AccountNotInitialized)?;
        if let Some(root) = self.app_password_open_root(identity.account_id())? {
            return Ok(root);
        }
        let key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
        if self.store().vault().load(key)?.protector_kind() == VaultProtectorKind::PasswordArgon2id
        {
            return Err(LocalRootUnlockError::AppPasswordRequired);
        }
        let root = self.store().vault().unlock_root_platform_user(key).await?;
        if root.root().account_id() != identity.account_id() {
            root.lock();
            return Err(LocalRootUnlockError::RootIdentityMismatch);
        }
        // A root operation: the restore grants due go out with it.
        self.issue_restore_rendezvous_grants(&root, hub_core::time::unix_now_ms_saturating())
            .await;
        Ok(root)
    }

    /// Opens a password-sealed root with the app password, recording the
    /// attempt in both vaults' existing throttles. The duress password is a
    /// wrong one here, even when a copy is already open.
    pub async fn unlock_local_root_with_password(
        &self,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<RootVaultSession, LocalRootUnlockError> {
        let identity = self
            .activate_local_account()?
            .ok_or(LocalRootUnlockError::AccountNotInitialized)?;
        let _operation = self.app_password.operations.lock().await;
        let key = VaultKey::new(identity.account_id(), VaultRecordKind::Root);
        // The duress password opens nothing here, cached copy or not.
        if deadhand::duress_matches(self.store().data_dir(), &password) {
            return Err(LocalRootUnlockError::AppPassword(
                self.password_unlock_error(
                    key,
                    VaultAccessError::Vault(VaultError::UnlockFailed),
                    now_ms,
                ),
            ));
        }
        let sealed = self.store().vault().load(key)?;
        if sealed.protector_kind() != VaultProtectorKind::PasswordArgon2id {
            // The root stays with the OS keystore, but the app password still
            // gates the action that asked for it.
            match self
                .unlock_with_app_password(identity, password, now_ms)
                .await
            {
                Ok(device) => device.lock(),
                Err(AppPasswordError::NotSet) => {}
                Err(error) => return Err(error.into()),
            }
            if let Some(root) = self.app_password_open_root(identity.account_id())? {
                return Ok(root);
            }
            return self.unlock_local_root_platform_user().await;
        }
        if let Some(root) = self.app_password_open_root(identity.account_id())? {
            // Never hand out the open copy without checking the entry. The
            // root's own password is what opens it, so a root whose password
            // differs from the device's (a journal lost after the device swap)
            // still verifies against the sealed record.
            let device_checked = match self
                .unlock_with_app_password(identity, password.clone(), now_ms)
                .await
            {
                Ok(device) => {
                    device.lock();
                    true
                }
                Err(AppPasswordError::Wrong { .. } | AppPasswordError::NotSet) => false,
                Err(error) => return Err(error.into()),
            };
            if !device_checked {
                let verified = self
                    .unlock_root_password_blocking(key, &password, now_ms)
                    .await
                    .map_err(|error| self.password_unlock_error(key, error, now_ms))?;
                verified.lock();
            }
            return Ok(root);
        }
        let root = self
            .unlock_root_password_blocking(key, &password, now_ms)
            .await
            .map_err(|error| self.password_unlock_error(key, error, now_ms))?;
        if root.root().account_id() != identity.account_id() {
            root.lock();
            return Err(LocalRootUnlockError::RootIdentityMismatch);
        }
        // A root operation: the restore grants due go out with it.
        self.issue_restore_rendezvous_grants(&root, now_ms).await;
        drop(_operation);
        Ok(root)
    }

    /// Opens the root with the app password and adds one holder for the
    /// action ([`Self::close_root_action`] releases it).
    pub async fn open_local_root_with_password(
        &self,
        password: VaultPassword,
        now_ms: u64,
    ) -> Result<RootVaultSession, LocalRootUnlockError> {
        let root = self
            .unlock_local_root_with_password(password, now_ms)
            .await?;
        let stored = root.duplicate()?;
        if let Some(previous) = self.hold_app_password_root(stored) {
            previous.lock();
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
        .filter(|address| address.is_unicast())
        .collect::<Vec<_>>();
    values.sort_unstable();
    values.dedup();
    DeviceRouteDirectAddresses::new(values)
}

/// NW-8: a relay the signed route may not name (a user's plain-`http` relay on this computer)
/// is left out of it; the endpoint still uses it.
fn bounded_relays(values: impl Iterator<Item = String>) -> Result<RelayUrls, LimitError> {
    let mut values = values
        .filter(|relay| {
            !relay.starts_with("http://") || hub_core::manifest::route_relay_url_allowed(relay)
        })
        .map(BoundedString::new)
        .collect::<Result<Vec<_>, _>>()?;
    values.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    values.dedup_by(|left, right| left.as_str() == right.as_str());
    RelayUrls::new(values)
}

/// [`route_addresses`] of `endpoint`'s shareable address ([`hub_net::shareable_addr`]): in
/// privacy mode its relays alone, and no address at all without one, never its LAN address.
fn shared_route_addresses(
    endpoint: &IrohEndpoint,
) -> Result<(DeviceRouteDirectAddresses, RelayUrls), LimitError> {
    route_addresses(&hub_net::shareable_addr(endpoint))
}

/// The addresses a signed device route hands out (PRIV-2): its relay URLs
/// alone while it has one, because a route reaches friends and strangers
/// alike in a hub card or a code ticket and must not carry a public or LAN
/// IP address. A local-only endpoint has no relay and keeps its direct
/// addresses so it can be dialed at all. Direct paths after the handshake
/// come from iroh's normal route exchange, not from this signed route.
fn route_addresses(
    endpoint_addr: &IrohEndpointAddr,
) -> Result<(DeviceRouteDirectAddresses, RelayUrls), LimitError> {
    let relay_urls = bounded_relays(endpoint_addr.relay_urls().map(|relay| relay.to_string()))?;
    let direct_addresses = if relay_urls.is_empty() {
        bounded_addresses(endpoint_addr.ip_addrs().copied())?
    } else {
        DeviceRouteDirectAddresses::new(Vec::new())?
    };
    Ok((direct_addresses, relay_urls))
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
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|ClockError::Overflow| LocalDeviceBindError::SystemTimeOverflow)
}

/// The root one imported Enable admin action creates, under the device's own
/// protector.
enum ImportedRoot {
    Password(VaultRecord),
    Platform(hub_crypto::PendingPlatformVaultRecord),
}

impl ImportedRoot {
    fn record(&self) -> &VaultRecord {
        match self {
            Self::Password(record) => record,
            Self::Platform(pending) => pending.record(),
        }
    }

    fn commit(self) {
        if let Self::Platform(pending) = self {
            let _record = pending.commit();
        }
    }

    async fn discard(self) {
        if let Self::Platform(pending) = self {
            let _ = pending.discard().await;
        }
    }
}

/// The password the imported root takes: the device's app password when the
/// device is password-sealed, none when it stays with the OS keystore.
fn imported_root_password(
    password_sealed: bool,
    app_password: Option<&VaultPassword>,
) -> Result<Option<VaultPassword>, LocalRootImportError> {
    if password_sealed {
        Ok(Some(
            app_password
                .cloned()
                .ok_or(LocalRootImportError::AppPasswordRequired)?,
        ))
    } else {
        Ok(None)
    }
}

/// Seals the imported root with the device's protector: the app password when
/// the device has one, the OS keystore otherwise.
async fn seal_imported_root(
    mnemonic: &AccountMnemonic,
    password: Option<&VaultPassword>,
) -> Result<ImportedRoot, LocalRootImportError> {
    Ok(match password {
        // The Argon2 sealing runs on the blocking pool, never on a runtime worker.
        Some(password) => {
            let words = mnemonic.expose_words();
            let password = password.clone();
            let sealed = tokio::task::spawn_blocking(move || {
                let mnemonic = AccountMnemonic::import(words.as_str())
                    .map_err(|_| VaultError::InvalidPayload)?;
                VaultRecord::seal_root_password(&mnemonic, &password, &mut OsEntropy)
            })
            .await
            .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()))?;
            ImportedRoot::Password(sealed)
        }
        None => ImportedRoot::Platform(
            VaultRecord::seal_root_platform_user(mnemonic, &mut OsEntropy).await?,
        ),
    })
}

#[derive(Debug, thiserror::Error)]
pub enum LocalRootUnlockError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("the app password is required to open the root vault")]
    AppPasswordRequired,
    #[error("unlocked root key does not match the durable local identity")]
    RootIdentityMismatch,
    #[error(transparent)]
    Vault(#[from] VaultAccessError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Record(#[from] VaultError),
    #[error(transparent)]
    AppPassword(#[from] crate::AppPasswordError),
    #[error(transparent)]
    Activation(#[from] LocalAccountActivationError),
}

#[derive(Debug, thiserror::Error)]
pub enum LocalRootImportError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("the app password is required to re-seal this device")]
    AppPasswordRequired,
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
    AppPassword(#[from] crate::AppPasswordError),
    #[error(transparent)]
    DeviceUnlock(#[from] LocalDeviceUnlockError),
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
mod test_hooks;
#[cfg(test)]
pub(crate) use test_hooks::*;

#[cfg(not(test))]
fn run_after_local_device_route_prepare_hook(_account_id: hub_core::ids::AccountId) {}

#[cfg(test)]
mod tests;
