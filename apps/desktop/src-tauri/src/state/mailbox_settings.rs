//! Installed or explicitly chosen service pins configure the current mailbox client.
//! Configuration grants no placement/readiness; account setup and control keep their own gates.
use super::settings_file::write_settings_file;
use super::{DesktopState, DesktopStateError, encode_id, now_ms};
pub use hub_app::mailbox::configuration::catalog;
use hub_net::{
    EndpointMode, RelayChoice,
    mailbox_probe::{ProbeError, ProbeRequest, probe_mailbox},
};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError, atomic::Ordering},
    time::Duration,
};
#[cfg(test)]
#[path = "mailbox_settings/catalog/tests.rs"]
pub(crate) mod catalog_tests;
pub use catalog::{CatalogSources, MailboxCatalogSource};

const SETTINGS_FILE: &str = "mailbox-settings.json";
pub(super) const CATALOG_ENV: &str = "HUB_MAILBOX_CATALOG";
const CATALOG_RESOURCE: &str = "mailbox-catalog.json";
// TODO_COORDINATOR_MAILBOX_CATALOG: pin eu-1/us-1 from yappers-server mailbox-catalog after deployment.
const BUNDLED_CATALOG: &[u8] = include_bytes!("../../operator/mailbox-catalog.json");

/// Explicit local configuration; endpoint-only routes confer no service authority.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "choice", rename_all = "snake_case", deny_unknown_fields)]
pub enum MailboxSetting {
    #[default]
    Operator,
    Custom {
        sources: CatalogSources,
    },
}
impl MailboxSetting {
    fn code(&self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Custom { .. } => "custom",
        }
    }
}

pub(super) struct DesktopMailboxSettings {
    path: PathBuf,
    operator: CatalogSources,
    choice: Mutex<MailboxSetting>,
    probe: tokio::sync::Mutex<()>,
}
impl DesktopMailboxSettings {
    pub(super) fn open(data_dir: &Path, operator: CatalogSources) -> Self {
        let path = data_dir.join(SETTINGS_FILE);
        let choice = read_setting(&path).unwrap_or_else(|error| {
            tracing::warn!(%error, "mailbox configuration could not be read");
            MailboxSetting::default()
        });
        Self {
            path,
            operator,
            choice: Mutex::new(choice),
            probe: tokio::sync::Mutex::new(()),
        }
    }
    fn choice(&self) -> MailboxSetting {
        self.choice
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    fn sources(&self, choice: &MailboxSetting) -> Vec<MailboxCatalogSource> {
        let mut result = self.operator.as_slice().to_vec();
        if let MailboxSetting::Custom { sources } = choice {
            result.extend(
                sources
                    .as_slice()
                    .iter()
                    .filter(|source| {
                        !self
                            .operator
                            .as_slice()
                            .iter()
                            .any(|operator| operator.store_id == source.store_id)
                    })
                    .cloned(),
            );
        }
        result
    }
    pub(super) fn install(&self, app: &hub_app::HubApp) -> Result<(), DesktopStateError> {
        let choice = self.choice();
        let load = catalog::compile(&self.sources(&choice))
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        app.configure_mailbox_catalog(load.catalog)
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)
    }
}
fn read_setting(path: &Path) -> Result<MailboxSetting, catalog::CatalogFileError> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(MailboxSetting::default());
        }
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take((catalog::MAX_CATALOG_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > catalog::MAX_CATALOG_FILE_BYTES {
        return Err(catalog::CatalogFileError::Limit);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

/// APK assets use the compiled installed catalog; other shells prefer their resource file.
pub(crate) fn installed_catalog(resource_dir: Option<&Path>) -> CatalogSources {
    if cfg!(target_os = "android") {
        return bundled_catalog();
    }
    let path = std::env::var_os(CATALOG_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| resource_dir.map(|dir| dir.join(CATALOG_RESOURCE)));
    let Some(path) = path else {
        return bundled_catalog();
    };
    match catalog::read(&path) {
        Ok(Some(sources)) => sources,
        Ok(None) => bundled_catalog(),
        Err(error) => {
            tracing::warn!(%error, "installed mailbox catalog could not be read");
            bundled_catalog()
        }
    }
}
fn bundled_catalog() -> CatalogSources {
    catalog::decode(BUNDLED_CATALOG).unwrap_or_else(|error| {
        tracing::warn!(%error, "bundled mailbox catalog could not be read");
        CatalogSources::default()
    })
}

impl DesktopState {
    /// Reports configuration, independently of durable signup and active account placement.
    pub async fn mailbox_settings(&self) -> Result<MailboxSettingsResponse, DesktopStateError> {
        let choice = self.mailbox_settings.choice();
        let load = catalog::compile(&self.mailbox_settings.sources(&choice))
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        let operator = catalog::compile(self.mailbox_settings.operator.as_slice())
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        let status = if load.catalog.stores().next().is_some() {
            self.mailbox_account_setup_status()
        } else if load.issues.is_empty() {
            MailboxConfigurationStatus::MissingCatalog
        } else {
            MailboxConfigurationStatus::Unavailable
        };
        Ok(MailboxSettingsResponse {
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
            status,
            choice: choice.code(),
            custom_sources: match choice {
                MailboxSetting::Custom { sources } => Some(sources),
                _ => None,
            },
            operator_available: operator.catalog.stores().next().is_some(),
            configured_stores: load
                .catalog
                .stores()
                .map(|store| encode_id(store.pin().store_id().as_bytes()))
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
        let load = catalog::compile(&self.mailbox_settings.sources(&setting))
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        let generation = {
            let _operation = self.operations.lock().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            self.network_generation_value.load(Ordering::Acquire)
        };
        let restarted = {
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
            let mut network = self.network.lock().await;
            self.require_app_unlocked()?;
            let previous_relays = self.relay_settings.choice();
            let relays_changed = match relays {
                Some(relays) => self.relay_settings.apply_changed(relays, &mut network)?,
                None => false,
            };
            if write_settings_file(&self.mailbox_settings.path, &setting).is_err() {
                if relays_changed {
                    self.relay_settings
                        .apply_changed(previous_relays, &mut network)?;
                }
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            *self
                .mailbox_settings
                .choice
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = setting;
            self.app
                .configure_mailbox_catalog(load.catalog)
                .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
            self.push_settings.network_changed();
            self.restart_network_for_settings(&mut network, generation)
                .await
        };
        if restarted {
            let _ = self.prepare_friend_invite_if_network_running().await;
        }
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
        let Ok(corrected_now_ms) = now_ms() else {
            return MailboxTestResponse::failed("unavailable");
        };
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
    status: MailboxConfigurationStatus,
    delivery_health: hub_app::DeliveryHealth,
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
