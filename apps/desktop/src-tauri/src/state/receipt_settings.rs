//! This account's delivery and read receipt choice.
//!
//! `ReceiptPreference` already lives in the mailbox repository, where every receipt path
//! rechecks it before creating or sending work. This module exposes that exact stored
//! choice to Settings: missing means on, as Signal and WhatsApp default read receipts on,
//! and off means this device neither emits nor displays receipts. There is no second
//! preference file and no cached copy to drift from the repository.

use crate::state::{DesktopState, DesktopStateError};
use hub_store::mailbox::receipt_intent::ReceiptPreference;
use serde::{Deserialize, Serialize};

/// This account's receipt choice, as `get_receipt_settings` and `set_receipt_settings`
/// carry it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReceiptSettings {
    pub read_receipts: bool,
}

impl DesktopState {
    fn receipt_account(&self) -> Result<hub_core::ids::AccountId, DesktopStateError> {
        self.app
            .store()
            .local_identity()
            .map_err(|_| DesktopStateError::ReceiptSettingsUnavailable)?
            .map(|identity| identity.account_id())
            .ok_or(DesktopStateError::StateUnavailable)
    }

    /// This account's receipt choice, read from the same row the mailbox enforces after
    /// applying the latest signed account setting synced from another device.
    pub fn receipt_settings(&self) -> Result<ReceiptSettings, DesktopStateError> {
        let account = self.receipt_account()?;
        self.app
            .apply_read_receipts_setting(account)
            .map_err(|_| DesktopStateError::ReceiptSettingsUnavailable)?;
        let preference = self
            .app
            .store()
            .mailbox()
            .receipt_preference(account)
            .map_err(|_| DesktopStateError::ReceiptSettingsUnavailable)?;
        Ok(ReceiptSettings {
            read_receipts: preference == ReceiptPreference::Enabled,
        })
    }

    /// Persists this account's receipt choice; owed work rechecks it before every send.
    pub async fn set_receipt_settings(
        &self,
        settings: ReceiptSettings,
    ) -> Result<ReceiptSettings, DesktopStateError> {
        let _operation = self.operations.write().await;
        if self
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(DesktopStateError::ReceiptSettingsUnavailable);
        }
        let account = self.receipt_account()?;
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(|_| DesktopStateError::ReceiptSettingsUnavailable)?;
        self.app
            .account_checkpoints()
            .publish_read_receipts(
                device.signing_device(),
                settings.read_receipts,
                super::now_ms()?,
            )
            .map_err(|_| DesktopStateError::ReceiptSettingsUnavailable)?;
        self.app
            .store()
            .mailbox()
            .set_receipt_preference(
                account,
                if settings.read_receipts {
                    ReceiptPreference::Enabled
                } else {
                    ReceiptPreference::Disabled
                },
            )
            .map_err(|_| DesktopStateError::ReceiptSettingsUnavailable)?;
        Ok(settings)
    }

    /// Applies a setting another device of this account synced, at startup.
    pub(super) fn apply_receipt_settings(&self) {
        let Ok(account) = self.receipt_account() else {
            return;
        };
        if let Err(error) = self.app.apply_read_receipts_setting(account) {
            eprintln!("Hub desktop read receipt setting was not applied: {error}");
        }
    }
}
