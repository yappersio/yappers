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

#[derive(Default)]
pub(crate) struct MailboxConfiguration {
    catalog: Arc<MailboxCatalog>,
    providers: Vec<hub_core::mailbox::ids::StoreId>,
}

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
            .map(|configuration| Arc::clone(&configuration.catalog))
            .map_err(|_| MailboxError::StateChanged)
    }

    /// Installs a fully checked configuration from the settings/startup owner.
    /// That owner reconciles its existing account runtime after this replacement.
    /// This method performs no network work and never adds global relay trust.
    pub fn configure_mailbox_catalog(&self, catalog: MailboxCatalog) -> MailboxResult<()> {
        let selected = catalog
            .stores()
            .take(2)
            .map(|store| store.pin().store_id())
            .collect();
        self.configure_mailbox_providers(catalog, selected)
    }

    /// Selected receive providers are separate from the service pins retained for frozen work.
    pub fn mailbox_providers(&self) -> MailboxResult<Vec<hub_core::mailbox::ids::StoreId>> {
        self.mailbox_catalog
            .lock()
            .map(|configuration| configuration.providers.clone())
            .map_err(|_| MailboxError::StateChanged)
    }

    /// Refuses a selection that cannot fit beside the retained stores needed by frozen work.
    pub fn check_mailbox_provider_change(
        &self,
        providers: &[hub_core::mailbox::ids::StoreId],
    ) -> MailboxResult<()> {
        for account in pins::accounts(self)? {
            let retained = self.store().mailbox().owned_store_headers(account)?.stores;
            let count = retained
                .iter()
                .chain(providers)
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            if count > 3 {
                return Err(MailboxError::StoreLimit);
            }
        }
        Ok(())
    }

    /// Saves a bounded receive selection without removing trusted historical service pins.
    pub fn configure_mailbox_providers(
        &self,
        catalog: MailboxCatalog,
        mut providers: Vec<hub_core::mailbox::ids::StoreId>,
    ) -> MailboxResult<()> {
        providers.sort_unstable();
        providers.dedup();
        if providers.len() > 2 || providers.iter().any(|store| catalog.pin(*store).is_none()) {
            return Err(MailboxError::InvalidInput("selected mailbox providers"));
        }
        let accounts = pins::accounts(self).unwrap_or_else(|error| {
            tracing::debug!(%error, "mailbox configuration waits for account inspection");
            Default::default()
        });
        for account in &accounts {
            if let Err(error) = self
                .store()
                .mailbox()
                .cleanup_store_enrollments(*account, |store| providers.contains(&store))
            {
                tracing::warn!(%error, "mailbox enrollment cleanup remains pending");
            }
        }
        *self
            .mailbox_catalog
            .lock()
            .map_err(|_| MailboxError::StateChanged)? = MailboxConfiguration {
            catalog: Arc::new(catalog),
            providers,
        };
        for account in accounts {
            self.signal_mailbox_work(account);
        }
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
        if !self
            .store()
            .mailbox()
            .discovery_publication_confirmed(account)?
        {
            let now = self
                .message_clock()
                .now_ms(hub_core::time::unix_now_ms_saturating());
            let prepared = self
                .prepared_local_hub_card(now)
                .map_err(|_| CodeError::Binding)?
                .ok_or(MailboxError::PendingAuthority)?;
            let card = prepared.card();
            if card.unsigned.signer_device_id != device.device_id()
                || card.unsigned.signer_device_generation != device.generation()
                || card.unsigned.signer_public_key != device.signing_key().public_key()
            {
                return Err(CodeError::Binding);
            }
            let discovery = hub_core::mailbox::request::FriendDiscovery {
                account_id: account,
                name: hub_core::bounded::BoundedBytes::new(name.as_bytes().to_vec())
                    .map_err(|_| CodeError::Binding)?,
                ext: hub_core::mailbox::request::FriendDiscoveryExtensions {
                    direct_card: Some(device.encode_direct_friend_card(card)?),
                    ..Default::default()
                },
            };
            return Ok(FriendInvite::new(&discovery)?);
        }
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
