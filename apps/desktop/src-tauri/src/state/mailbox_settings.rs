//! Installed or explicitly chosen service pins configure the current mailbox client.
//! Configuration grants no placement/readiness; account setup and control keep their own gates.
use super::settings_file::write_settings_file;
use super::{DesktopState, DesktopStateError, encode_id, now_ms};
pub use hub_app::mailbox::configuration::catalog;
use hub_core::sync::LockExt;
use hub_net::{
    EndpointMode, RelayChoice,
    mailbox_probe::{ProbeError, ProbeRequest, probe_mailbox},
};
use serde::Serialize;
use std::{sync::atomic::Ordering, time::Duration};
#[cfg(test)]
#[path = "mailbox_settings/catalog/tests.rs"]
pub(crate) mod catalog_tests;
pub use catalog::{CatalogSources, MailboxCatalogSource};

mod configuration;
mod switching;
pub(super) use configuration::DesktopMailboxSettings;
pub use configuration::MailboxSetting;
use configuration::TRUSTED_FILE;
pub(crate) use configuration::installed_catalog;
#[cfg(all(test, windows))]
use configuration::read_setting;
#[cfg(test)]
use configuration::{BUNDLED_CATALOG, SETTINGS_FILE, bundled_catalog};

impl DesktopState {
    /// Every mailbox pin this device trusts now: the bundled ones and the current choice's. The
    /// community list never offers one of these store ids under another key.
    pub(crate) fn mailbox_known_pins(&self) -> Vec<MailboxCatalogSource> {
        self.mailbox_settings
            .sources(&self.mailbox_settings.choice())
    }

    /// The pins the current mailbox choice selects.
    pub(crate) fn mailbox_selected_pins(&self) -> Vec<MailboxCatalogSource> {
        self.mailbox_settings
            .selected(&self.mailbox_settings.choice())
    }

    /// Reports configuration, independently of durable signup and active account placement.
    pub async fn mailbox_settings(&self) -> Result<MailboxSettingsResponse, DesktopStateError> {
        let choice = self.mailbox_settings.choice();
        let load = catalog::compile(&self.mailbox_settings.selected(&choice))
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        let operator = catalog::compile(self.mailbox_settings.operator.as_slice())
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        let status = if self.mailbox_settings.unavailable.load(Ordering::Acquire) {
            MailboxConfigurationStatus::Unavailable
        } else if load.catalog.stores().next().is_some() {
            self.mailbox_account_setup_status()
        } else if load.issues.is_empty() {
            MailboxConfigurationStatus::MissingCatalog
        } else {
            MailboxConfigurationStatus::Unavailable
        };
        let signup = self
            .app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .and_then(|identity| self.app.mailbox_signup_progress(identity.account_id()));
        Ok(MailboxSettingsResponse {
            pending_devices: self
                .app
                .store()
                .local_identity()
                .ok()
                .flatten()
                .and_then(|identity| {
                    self.app
                        .store()
                        .mailbox()
                        .pending_store_enrollments(identity.account_id())
                        .ok()
                })
                .unwrap_or_default()
                .into_iter()
                .flat_map(|pending| pending.missing.into_inner())
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            account_id: self
                .app
                .store()
                .local_identity()
                .ok()
                .flatten()
                .map(|identity| data_encoding::HEXLOWER.encode(identity.account_id().as_bytes())),
            can_change: self
                .app
                .store()
                .local_identity()
                .ok()
                .flatten()
                .is_some_and(|identity| identity.kind() == hub_store::LocalIdentityKind::Root),
            delivery_health: match status {
                MailboxConfigurationStatus::Configured => self
                    .app
                    .store()
                    .local_identity()
                    .ok()
                    .flatten()
                    .map_or(hub_app::DeliveryHealth::Unknown, |i| {
                        self.app.mailbox_delivery_health(i.account_id())
                    }),
                MailboxConfigurationStatus::SetupPending => hub_app::DeliveryHealth::Unknown,
                _ => hub_app::DeliveryHealth::Unavailable,
            },
            signup,
            status,
            choice: choice.code(),
            custom_sources: match choice {
                MailboxSetting::Custom { sources } | MailboxSetting::Mixed { sources } => {
                    Some(sources)
                }
                _ => None,
            },
            operator_available: operator.catalog.stores().next().is_some(),
            configured_stores: self
                .app
                .mailbox_providers()
                .unwrap_or_default()
                .into_iter()
                .map(|store| encode_id(store.as_bytes()))
                .collect(),
            unavailable_stores: load
                .issues
                .iter()
                .map(|issue| encode_id(issue.store.as_bytes()))
                .collect(),
        })
    }
    fn mailbox_account_setup_status(&self) -> MailboxConfigurationStatus {
        let identity = match self.app.store().local_identity() {
            Ok(Some(identity)) => identity,
            Ok(None) => return MailboxConfigurationStatus::SetupPending,
            Err(_) => return MailboxConfigurationStatus::Unavailable,
        };
        let owner = match self
            .app
            .store()
            .mailbox()
            .current_control_image(identity.account_id())
        {
            Ok(Some(owner)) => owner,
            Ok(None) => return MailboxConfigurationStatus::SetupPending,
            Err(_) => return MailboxConfigurationStatus::Unavailable,
        };
        if !owner.row().discovery_ready {
            return MailboxConfigurationStatus::SetupPending;
        }
        let locator = match owner.row().own_authority.decode() {
            Ok(locator) => locator,
            Err(_) => return MailboxConfigurationStatus::Unavailable,
        };
        let installed = locator
            .routes
            .as_slice()
            .iter()
            .map(|route| route.decode()?.store.decode().map(|store| store.store_id))
            .collect::<Result<Vec<_>, _>>();
        let (Ok(installed), Ok(providers)) = (installed, self.app.mailbox_providers()) else {
            return MailboxConfigurationStatus::Unavailable;
        };
        if installed != providers {
            return MailboxConfigurationStatus::SetupPending;
        }
        let current = match self.app.current_manifest_authority(identity.account_id()) {
            Ok(current) => current,
            Err(_) => return MailboxConfigurationStatus::Unavailable,
        };
        if locator.is_latest() || locator.manifest_id != current.manifest().manifest_id.into_bytes()
        {
            MailboxConfigurationStatus::SetupPending
        } else {
            MailboxConfigurationStatus::Configured
        }
    }
    /// Saves explicit pins and exact catalog bytes, then reconciles the existing runtime.
    pub async fn set_mailbox_settings(
        &self,
        setting: MailboxSetting,
    ) -> Result<MailboxSettingsResponse, DesktopStateError> {
        self.apply_mailbox_setting(setting, None).await?;
        self.mailbox_settings().await
    }
    pub(super) async fn apply_mailbox_setting(
        &self,
        setting: MailboxSetting,
        relays: Option<RelayChoice>,
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        let sources = self.mailbox_settings.trusted_sources(&self.app, &setting)?;
        let load = catalog::compile(&sources)
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        let providers = self.mailbox_settings.providers(&setting, &load.catalog)?;
        if let Some(identity) = self
            .app
            .store()
            .local_identity()
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?
            && let Some(owner) = self
                .app
                .store()
                .mailbox()
                .current_control_image(identity.account_id())
                .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?
            && providers
                != self
                    .app
                    .mailbox_providers()
                    .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?
        {
            if identity.kind() != hub_store::LocalIdentityKind::Root {
                return Err(DesktopStateError::MailboxSettingsInUse);
            }
            self.app
                .store()
                .mailbox()
                .require_mailbox_checks(
                    identity.account_id(),
                    identity.device_id(),
                    &providers,
                    hub_app::mailbox::switching::selection_fingerprint(&load.catalog, &providers),
                    owner.row().authority_epoch,
                    now_ms(),
                    true,
                )
                .map_err(|_| DesktopStateError::MailboxSettingsInUse)?;
        }
        if providers.is_empty()
            && self
                .app
                .store()
                .local_identity()
                .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?
                .is_some_and(|identity| {
                    self.app
                        .store()
                        .mailbox()
                        .current_control_image(identity.account_id())
                        .ok()
                        .flatten()
                        .is_some()
                })
        {
            return Err(DesktopStateError::MailboxSettingsInUse);
        }
        let generation = {
            let _operation = self.operations.write().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            self.network_generation_value.load(Ordering::Acquire)
        };
        {
            let _transition = self.network_owner_transition.lock().await;
            if !self.network_generation_is_current(generation) {
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            self.app
                .check_mailbox_catalog_change(&load.catalog)
                .map_err(|error| match error {
                    hub_store::mailbox::MailboxError::ConfigurationInUse => {
                        DesktopStateError::MailboxSettingsInUse
                    }
                    _ => DesktopStateError::MailboxSettingsUnavailable,
                })?;
            self.app
                .check_mailbox_provider_change(&providers)
                .map_err(|error| match error {
                    hub_store::mailbox::MailboxError::StoreLimit => {
                        DesktopStateError::MailboxSettingsInUse
                    }
                    _ => DesktopStateError::MailboxSettingsUnavailable,
                })?;
            let mut network = self.network.lock().await;
            self.require_app_unlocked()?;
            let previous_relays = self.relay_settings.choice();
            let relays_changed = match relays {
                Some(relays) => self.relay_settings.apply_changed(relays, &mut network)?,
                None => false,
            };
            let trusted = CatalogSources::new(sources)
                .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
            let trusted_path = self.mailbox_settings.path.with_file_name(TRUSTED_FILE);
            if write_settings_file(&trusted_path, &trusted).is_err()
                || write_settings_file(&self.mailbox_settings.path, &setting).is_err()
            {
                if relays_changed {
                    self.relay_settings
                        .apply_changed(previous_relays, &mut network)?;
                }
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            *self.mailbox_settings.choice.lock_unpoisoned() = setting;
            *self.mailbox_settings.trusted.lock_unpoisoned() = trusted;
            self.app
                .configure_mailbox_providers(load.catalog, providers)
                .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
            self.mailbox_settings
                .unavailable
                .store(false, Ordering::Release);
            self.push_settings.network_changed();
            self.restart_network_for_settings(&mut network, generation)
                .await
        };
        Ok(())
    }
    /// Performs an effect-free Describe against an independently supplied pin.
    pub async fn test_mailbox(&self, source: MailboxCatalogSource) -> MailboxTestResponse {
        let Ok(_probe) = self.mailbox_settings.probe.try_lock() else {
            return MailboxTestResponse::failed("unavailable");
        };
        if self.require_app_unlocked().is_err() || self.shutting_down.load(Ordering::Acquire) {
            return MailboxTestResponse::failed("unavailable");
        }
        let Ok(load) = catalog::compile(std::slice::from_ref(&source)) else {
            return MailboxTestResponse::failed("invalid_catalog");
        };
        let Some(configured) = load.catalog.get(source.store_id) else {
            return MailboxTestResponse::failed("invalid_catalog");
        };
        let Some(endpoint) = configured.endpoints().first() else {
            return MailboxTestResponse::failed("invalid_catalog");
        };
        let mode = self.connection_privacy.mode();
        if mode == EndpointMode::LocalOnly {
            return MailboxTestResponse::failed("unavailable");
        }
        let mut destination = hub_net::IrohEndpointAddr::new(*endpoint);
        for relay in configured.trusted_relays() {
            destination = destination.with_relay_url(relay.clone());
        }
        let mut request_id = [0; 16];
        if hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut request_id).is_err() {
            return MailboxTestResponse::failed("unavailable");
        }
        let corrected_now_ms = now_ms();
        let Ok(trusted_relays) =
            hub_core::bounded::BoundedVec::new(configured.trusted_relays().to_vec())
        else {
            return MailboxTestResponse::failed("invalid_catalog");
        };
        let request = ProbeRequest {
            destination,
            pin: configured.pin(),
            trusted_relays,
            request_id,
            corrected_now_ms,
            timeout: Duration::from_secs(10),
        };
        match probe_mailbox(request, mode, &self.relay_settings.choice()).await {
            Ok(outcome) => MailboxTestResponse {
                ok: true,
                connect_ms: Some(u64::try_from(outcome.elapsed().as_millis()).unwrap_or(u64::MAX)),
                error: None,
            },
            Err(ProbeError::Description(_) | ProbeError::UnsupportedProtocol { .. }) => {
                MailboxTestResponse::failed("not_a_mailbox")
            }
            Err(_) => MailboxTestResponse::failed("unreachable"),
        }
    }
}

/// Settings expose usable configuration without claiming account setup completion.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxSettingsResponse {
    pending_devices: usize,
    account_id: Option<String>,
    can_change: bool,
    status: MailboxConfigurationStatus,
    delivery_health: hub_app::DeliveryHealth,
    signup: Option<hub_app::mailbox::progress::MailboxSignupProgress>,
    choice: &'static str,
    custom_sources: Option<CatalogSources>,
    operator_available: bool,
    configured_stores: Vec<String>,
    unavailable_stores: Vec<String>,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum MailboxConfigurationStatus {
    MissingCatalog,
    SetupPending,
    Configured,
    Unavailable,
}
/// The complete authenticated Describe outcome.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxTestResponse {
    ok: bool,
    connect_ms: Option<u64>,
    error: Option<&'static str>,
}
impl MailboxTestResponse {
    const fn failed(error: &'static str) -> Self {
        Self {
            ok: false,
            connect_ms: None,
            error: Some(error),
        }
    }
}

#[cfg(test)]
mod tests;
