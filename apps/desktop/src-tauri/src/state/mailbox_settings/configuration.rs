//! Explicit provider choice and retained pins use the existing bounded catalog configuration.
use super::super::settings_file::{SettingsFileError, read_settings_file_with_limit};
use super::{CatalogSources, DesktopStateError, MailboxCatalogSource, catalog};
use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
pub(super) const SETTINGS_FILE: &str = "mailbox-settings.json";
/// Providers one device uses at once (primary and secondary), as `configure_mailbox_providers`
/// accepts them.
const MAX_PROVIDERS: usize = 2;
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
    /// A salvaged choice through this owner's typed reader; the caller applies it as the
    /// Settings screen does.
    pub(in crate::state) fn read_salvaged(&self, from: &Path) -> Option<MailboxSetting> {
        read_setting(from).ok()
    }

    pub(super) fn choice(&self) -> MailboxSetting {
        self.choice.lock_unpoisoned().clone()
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
                .lock_unpoisoned()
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
        let selected_sources = self.selected(choice);
        let selected = catalog::compile(&selected_sources)
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        if matches!(choice,MailboxSetting::Custom {sources} if sources.as_slice().len()!=1)
            || matches!(choice,MailboxSetting::Mixed {sources} if sources.as_slice().len()!=1 || self.operator.as_slice().is_empty())
        {
            return Err(DesktopStateError::MailboxSettingsUnavailable);
        }
        // D04 (never-brick): the operator catalog may list more stores than one device uses,
        // and an entry that does not validate only drops itself. The device takes the usable
        // stores in the catalog's own order, at most `MAX_PROVIDERS`, so every device picks
        // the same ones. A user's own source that does not validate still refuses: it is
        // their only choice and the settings screen must say so.
        let user_issue = selected.issues.iter().any(|issue| {
            !self
                .operator
                .as_slice()
                .iter()
                .any(|source| source.store_id == issue.store)
        });
        if user_issue {
            return Err(DesktopStateError::MailboxSettingsUnavailable);
        }
        let mut providers = Vec::new();
        for source in &selected_sources {
            if providers.len() == MAX_PROVIDERS {
                break;
            }
            let Some(store) = selected.catalog.get(source.store_id) else {
                continue;
            };
            if providers.contains(&source.store_id) {
                continue;
            }
            if trusted
                .pin(store.pin().store_id())
                .is_none_or(|pin| pin.service_key() != store.pin().service_key())
            {
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            providers.push(store.pin().store_id());
        }
        if providers.is_empty() && !selected_sources.is_empty() {
            return Err(DesktopStateError::MailboxSettingsUnavailable);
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
    match read_settings_file_with_limit::<MailboxSetting>(
        path,
        catalog::MAX_CATALOG_FILE_BYTES as u64,
    ) {
        Ok(Some(setting)) => Ok(setting),
        Ok(None) => Ok(MailboxSetting::default()),
        Err(SettingsFileError::Io(error)) => Err(error.into()),
        Err(SettingsFileError::Parse(_)) => Err(catalog::CatalogFileError::Json(
            serde_json::Error::io(std::io::Error::other("mailbox settings are invalid")),
        )),
        Err(SettingsFileError::NeedsNewerApp { .. }) => {
            Err(catalog::CatalogFileError::NeedsNewerApp)
        }
    }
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
    match catalog::read_published(&path) {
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
