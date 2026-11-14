//! Explicit provider choice and retained pins use the existing bounded catalog configuration.
use super::super::settings_file::write_settings_file;
use super::{CatalogSources, DesktopStateError, MailboxCatalogSource, catalog};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
pub(super) const SETTINGS_FILE: &str = "mailbox-settings.json";
pub(super) const TRUSTED_FILE: &str = "mailbox-trusted-catalog.json";
const CATALOG_ENV: &str = "HUB_MAILBOX_CATALOG";
const CATALOG_RESOURCE: &str = "mailbox-catalog.json";
pub(super) const BUNDLED_CATALOG: &[u8] = include_bytes!("../../../operator/mailbox-catalog.json");

/// Explicit local configuration; endpoint-only routes confer no service authority.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "choice", rename_all = "snake_case", deny_unknown_fields)]
pub enum MailboxSetting {
    #[default]
    Operator,
    Custom {
        sources: CatalogSources,
    },
    Mixed {
        sources: CatalogSources,
    },
}
impl MailboxSetting {
    pub(super) fn code(&self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Custom { .. } => "custom",
            Self::Mixed { .. } => "mixed",
        }
    }
}

pub(in crate::state) struct DesktopMailboxSettings {
    pub(super) path: PathBuf,
    pub(super) operator: CatalogSources,
    pub(super) trusted: Mutex<CatalogSources>,
    pub(super) choice: Mutex<MailboxSetting>,
    pub(super) probe: tokio::sync::Mutex<()>,
    /// The saved choice could not be installed at start; the mailbox reports unavailable.
    pub(super) unavailable: AtomicBool,
}
impl DesktopMailboxSettings {
    pub(in crate::state) fn open(data_dir: &Path, operator: CatalogSources) -> Self {
        let path = data_dir.join(SETTINGS_FILE);
        let choice = read_setting(&path).unwrap_or_else(|error| {
            tracing::warn!(%error, "mailbox configuration could not be read");
            MailboxSetting::default()
        });
        let trusted = catalog::read(&data_dir.join(TRUSTED_FILE))
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "trusted mailbox catalog could not be read");
                None
            })
            .unwrap_or_default();
        Self {
            path,
            trusted: Mutex::new(trusted),
            operator,
            choice: Mutex::new(choice),
            probe: tokio::sync::Mutex::new(()),
            unavailable: AtomicBool::new(false),
        }
    }
    /// Imports a salvaged choice through the typed reader, refusing a catalog that does not
    /// compile; writes through the one settings writer and makes it current.
    pub(in crate::state) fn import_salvaged(&self, from: &Path) -> bool {
        let Ok(setting) = read_setting(from) else {
            return false;
        };
        if catalog::compile(&self.sources(&setting)).is_err() {
            return false;
        }
        if write_settings_file(&self.path, &setting).is_err() {
            return false;
        }
        *self.choice.lock().unwrap_or_else(PoisonError::into_inner) = setting;
        self.unavailable.store(false, Ordering::Release);
        true
    }

    pub(super) fn choice(&self) -> MailboxSetting {
        self.choice
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    pub(super) fn selected(&self, choice: &MailboxSetting) -> Vec<MailboxCatalogSource> {
        match choice {
            MailboxSetting::Operator => self.operator.as_slice().to_vec(),
            MailboxSetting::Custom { sources } => sources.as_slice().to_vec(),
            MailboxSetting::Mixed { sources } => {
                let mut selected = sources.as_slice().to_vec();
                selected.extend(self.operator.as_slice().first().cloned());
                selected
            }
        }
    }
    pub(super) fn sources(&self, choice: &MailboxSetting) -> Vec<MailboxCatalogSource> {
        let mut result = self.operator.as_slice().to_vec();
        let selected = match choice {
            MailboxSetting::Custom { sources } | MailboxSetting::Mixed { sources } => {
                sources.as_slice()
            }
            _ => &[],
        };
        result.extend(
            selected
                .iter()
                .filter(|source| {
                    !self
                        .operator
                        .as_slice()
                        .iter()
                        .any(|entry| entry.store_id == source.store_id)
                })
                .cloned(),
        );
        result
    }
    pub(super) fn trusted_sources(
        &self,
        app: &hub_app::HubApp,
        choice: &MailboxSetting,
    ) -> Result<Vec<MailboxCatalogSource>, DesktopStateError> {
        let mut sources = self.sources(choice);
        let selected = catalog::compile(&sources)
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        if app.check_mailbox_catalog_change(&selected.catalog).is_ok() {
            return Ok(sources);
        }
        let present = sources
            .iter()
            .map(|source| source.store_id)
            .collect::<std::collections::BTreeSet<_>>();
        sources.extend(
            self.trusted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_slice()
                .iter()
                .filter(|source| !present.contains(&source.store_id))
                .cloned(),
        );
        Ok(sources)
    }
    pub(super) fn providers(
        &self,
        choice: &MailboxSetting,
        trusted: &hub_net::mailbox_catalog::MailboxCatalog,
    ) -> Result<Vec<hub_core::mailbox::ids::StoreId>, DesktopStateError> {
        let selected = catalog::compile(&self.selected(choice))
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        if !selected.issues.is_empty()
            || selected.catalog.stores().count() > 2
            || matches!(choice,MailboxSetting::Custom {sources} if sources.as_slice().len()!=1)
            || matches!(choice,MailboxSetting::Mixed {sources} if sources.as_slice().len()!=1 || self.operator.as_slice().is_empty())
        {
            return Err(DesktopStateError::MailboxSettingsUnavailable);
        }
        let mut providers = Vec::new();
        for store in selected.catalog.stores() {
            if trusted
                .pin(store.pin().store_id())
                .is_none_or(|pin| pin.service_key() != store.pin().service_key())
            {
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            providers.push(store.pin().store_id());
        }
        Ok(providers)
    }
    /// Never fails the start: a choice this start cannot install leaves the mailbox unavailable
    /// until the owner saves a working one.
    pub(in crate::state) fn install_at_start(&self, app: &hub_app::HubApp) {
        if let Err(error) = self.install(app) {
            tracing::warn!(
                ?error,
                choice = self.choice().code(),
                "saved mailbox choice is unavailable"
            );
            self.unavailable.store(true, Ordering::Release);
        }
    }
    fn install(&self, app: &hub_app::HubApp) -> Result<(), DesktopStateError> {
        let choice = self.choice();
        let load = catalog::compile(&self.trusted_sources(app, &choice)?)
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        let providers = self.providers(&choice, &load.catalog)?;
        app.configure_mailbox_providers(load.catalog, providers)
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)
    }
}
pub(super) fn read_setting(path: &Path) -> Result<MailboxSetting, catalog::CatalogFileError> {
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
pub(super) fn bundled_catalog() -> CatalogSources {
    catalog::decode(BUNDLED_CATALOG).unwrap_or_else(|error| {
        tracing::warn!(%error, "bundled mailbox catalog could not be read");
        CatalogSources::default()
    })
}
