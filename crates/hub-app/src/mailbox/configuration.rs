//! Installed/user-approved catalog ownership. Network hints cannot enter this boundary.
//! An empty catalog leaves mailbox setup pending while existing live networking runs.

/// Shared bounded catalog configuration for application shells and headless commands.
pub mod catalog;
mod pins;

use super::codes::{CodeError, own_discovery};
use crate::HubApp;
use hub_core::friend_invite::FriendInvite;
use hub_crypto::DeviceKeyBundle;
use hub_net::mailbox_catalog::MailboxCatalog;
use hub_store::mailbox::{MailboxError, MailboxResult};
use std::sync::Arc;

impl HubApp {
    /// Settings-only observation of this account's existing receive owner.
    pub fn mailbox_delivery_health(
        &self,
        account: hub_core::ids::AccountId,
    ) -> crate::DeliveryHealth {
        self.mailbox_resources
            .get(account)
            .ok()
            .and_then(|r| {
                r.fetch_wake.lock().ok().map(|w| {
                    w.as_ref()
                        .map_or(crate::DeliveryHealth::Unknown, |h| h.delivery_health())
                })
            })
            .unwrap_or(crate::DeliveryHealth::Unknown)
    }

    /// Captures one immutable snapshot of explicitly configured service authorities.
    /// Carried introductions and Describe responses never mutate this catalog.
    pub fn mailbox_catalog(&self) -> MailboxResult<Arc<MailboxCatalog>> {
        self.mailbox_catalog
            .lock()
            .map(|catalog| Arc::clone(&catalog))
            .map_err(|_| MailboxError::StateChanged)
    }

    /// Installs a fully checked configuration from the settings/startup owner.
    /// That owner reconciles its existing account runtime after this replacement.
    /// This method performs no network work and never adds global relay trust.
    pub fn configure_mailbox_catalog(&self, catalog: MailboxCatalog) -> MailboxResult<()> {
        match pins::accounts(self) {
            Ok(accounts) => {
                for account in accounts {
                    if let Err(error) = self
                        .store()
                        .mailbox()
                        .cleanup_store_enrollments(account, |store| catalog.pin(store).is_some())
                    {
                        tracing::warn!(%error, "mailbox enrollment cleanup remains pending");
                    }
                }
            }
            Err(error) => {
                tracing::debug!(%error, "mailbox enrollment cleanup waits for account inspection")
            }
        }
        *self
            .mailbox_catalog
            .lock()
            .map_err(|_| MailboxError::StateChanged)? = Arc::new(catalog);
        Ok(())
    }

    /// Composes the account's current root/service-verifiable public discovery.
    /// Names are preserved exactly; no device route or inline governance enters a code.
    /// Missing setup remains PendingAuthority, never a fabricated successful publish.
    pub fn current_friend_invite(
        &self,
        device: &DeviceKeyBundle,
        name: &str,
    ) -> Result<FriendInvite, CodeError> {
        let identity = self
            .store()
            .local_identity()
            .map_err(MailboxError::from)?
            .ok_or(MailboxError::PendingAuthority)?;
        let account = identity.account_id();
        self.store()
            .mailbox()
            .check_current_device(account, device)?;
        let catalog = self.mailbox_catalog()?;
        let discovery = own_discovery(self.store(), account, name, |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })?;
        Ok(FriendInvite::new(&discovery)?)
    }
}
