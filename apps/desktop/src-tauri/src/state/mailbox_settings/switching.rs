//! Advanced-only attended checks and typed-confirmed selection use the running account endpoint.
use super::*;
use std::sync::Arc;

impl DesktopState {
    pub async fn check_mailbox_change(
        &self,
        setting: MailboxSetting,
    ) -> Result<Vec<hub_app::mailbox::switching::MailboxCheckReport>, DesktopStateError> {
        self.require_app_unlocked()?;
        let _probe = self
            .mailbox_settings
            .probe
            .try_lock()
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        let context = self
            .capture_network_operation_context(DesktopStateError::MailboxSettingsUnavailable)
            .await?;
        if context.identity.kind() != hub_store::LocalIdentityKind::Root {
            return Err(DesktopStateError::MailboxSettingsInUse);
        }
        let sources = self.mailbox_settings.trusted_sources(&self.app, &setting)?;
        let load = catalog::compile(&sources)
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        let providers = match self.mailbox_settings.providers(&setting, &load.catalog) {
            Ok(providers) if !providers.is_empty() => providers,
            _ => {
                let selected = self.mailbox_settings.selected(&setting);
                if !(1..=2).contains(&selected.len()) {
                    return Err(DesktopStateError::MailboxSettingsUnavailable);
                }
                let checked_at = now_ms()?;
                return Ok(selected
                    .into_iter()
                    .map(|source| hub_app::mailbox::switching::MailboxCheckReport {
                        store: source.store_id,
                        passed: 0,
                        reason: Some("identity"),
                        checked_at,
                    })
                    .collect());
            }
        };
        self.app
            .check_mailbox_provider_change(&providers)
            .map_err(|_| DesktopStateError::MailboxSettingsInUse)?;
        let root = self
            .app
            .unlock_local_root_platform_user()
            .await
            .map_err(|_| DesktopStateError::DeviceUnlock)?;
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(|_| DesktopStateError::DeviceUnlock)?;
        let endpoint = self
            .network
            .lock()
            .await
            .mailbox_endpoint()
            .ok_or(DesktopStateError::MailboxSettingsUnavailable)?;
        let catalog = Arc::new(load.catalog);
        let mut reports = Vec::new();
        for provider in &providers {
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            reports.push(
                hub_app::mailbox::switching::check_mailbox(
                    &self.app,
                    &root,
                    &endpoint,
                    device.signing_device(),
                    Arc::clone(&catalog),
                    &providers,
                    *provider,
                    now_ms()?,
                )
                .await,
            );
        }
        device.lock();
        root.lock();
        Ok(reports)
    }

    pub async fn confirm_mailbox_change(
        &self,
        setting: MailboxSetting,
        confirmation: String,
        language: String,
    ) -> Result<MailboxSettingsResponse, DesktopStateError> {
        self.require_app_unlocked()?;
        let context = self
            .capture_network_operation_context(DesktopStateError::MailboxSettingsUnavailable)
            .await?;
        if context.identity.kind() != hub_store::LocalIdentityKind::Root {
            return Err(DesktopStateError::MailboxSettingsInUse);
        }
        let sources = self.mailbox_settings.trusted_sources(&self.app, &setting)?;
        let load = catalog::compile(&sources)
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        let providers = self.mailbox_settings.providers(&setting, &load.catalog)?;
        let root = self
            .app
            .unlock_local_root_platform_user()
            .await
            .map_err(|_| DesktopStateError::DeviceUnlock)?;
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(|_| DesktopStateError::DeviceUnlock)?;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::MailboxSettingsUnavailable);
        }
        let result = hub_app::mailbox::switching::prepare_confirmed_change(
            &self.app,
            &root,
            device.signing_device(),
            &load.catalog,
            &providers,
            &confirmation,
            &language,
            now_ms()?,
        )
        .map_err(|_| DesktopStateError::MailboxSettingsInUse);
        device.lock();
        root.lock();
        result?;
        self.apply_mailbox_setting(setting, None).await?;
        self.mailbox_settings().await
    }
}
