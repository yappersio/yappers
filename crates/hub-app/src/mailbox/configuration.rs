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
        let Ok(providers) = self.mailbox_providers() else {
            return crate::DeliveryHealth::Unknown;
        };
        self.mailbox_resources
            .get(account)
            .ok()
            .and_then(|r| {
                r.fetch_wake.lock().ok().map(|w| {
                    w.as_ref().map_or(crate::DeliveryHealth::Unknown, |h| {
                        h.delivery_health(&providers)
                    })
                })
            })
            .unwrap_or(crate::DeliveryHealth::Unknown)
    }

    /// The installed configuration [`Self::mailbox_catalog`] starts from: the same `Arc` until
    /// the settings owner replaces it, so a reader can tell a replacement by pointer.
    pub(crate) fn configured_mailbox_catalog(&self) -> MailboxResult<Arc<MailboxCatalog>> {
        self.mailbox_catalog
            .lock()
            .map(|configuration| Arc::clone(&configuration.catalog))
            .map_err(|_| MailboxError::StateChanged)
    }

    /// Captures one immutable snapshot of explicitly configured service authorities.
    /// Carried introductions and Describe responses never mutate this catalog.
    pub fn mailbox_catalog(&self) -> MailboxResult<Arc<MailboxCatalog>> {
        let configured = self
            .mailbox_catalog
            .lock()
            .map(|configuration| Arc::clone(&configuration.catalog))
            .map_err(|_| MailboxError::StateChanged)?;
        let Some(identity) = self.store().local_identity()? else {
            return Ok(configured);
        };
        let account = identity.account_id();
        let Some(owner) = self.store().mailbox().current_control_image(account)? else {
            return Ok(configured);
        };
        let mut scoped = (*configured).clone();
        for store in self.store().mailbox().owned_store_headers(account)?.stores {
            let roster = self
                .store()
                .mailbox()
                .store_control(account, store)?
                .ok_or(MailboxError::PendingAuthority)?
                .roster
                .decode()?;
            scoped = scoped
                .with_account_roster(account, &roster)
                .map_err(|_| MailboxError::PendingAuthority)?;
        }
        let mut locator = owner.row().request_authority.decode()?;
        locator.manifest_id = [0; 32];
        locator.revision = 0;
        locator.plaintext_hash = [0; 32];
        let routes = locator
            .routes
            .into_inner()
            .into_iter()
            .map(|route| {
                let mut route = route.decode()?;
                route.record_id = [0; 32];
                hub_core::codec::CanonicalBytes::from_value(&route)
            })
            .collect::<Result<Vec<_>, _>>()?;
        locator.routes = hub_core::bounded::BoundedVec::new(routes)
            .map_err(|_| MailboxError::InvalidInput("own mailbox routes"))?;
        let access = hub_crypto::mailbox::verify_peer_mailbox_access(
            account,
            &owner.row().root_bootstrap.decode()?,
            &locator,
        )?;
        scoped = scoped
            .with_peer_access(&access)
            .map_err(|_| MailboxError::PendingAuthority)?;
        Ok(Arc::new(scoped))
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
        if let Some(identity) = self.store().local_identity()?
            && identity.kind() == hub_store::LocalIdentityKind::Paired
            && let Some(owner) = self
                .store()
                .mailbox()
                .current_control_image(identity.account_id())?
        {
            return owner
                .row()
                .own_authority
                .decode()?
                .routes
                .as_slice()
                .iter()
                .map(|route| Ok(route.decode()?.store.decode()?.store_id))
                .collect();
        }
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
            if count > hub_core::mailbox::sync_types::MAX_OWNED_STORES {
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use hub_core::{bounded::BoundedVec, codec::CanonicalBytes};
    use hub_crypto::mailbox::{PersistentDomain, verify_peer_mailbox_access};

    #[test]
    fn unusable_carried_endpoint_cannot_block_local_work_or_another_service() {
        let account = crate::friend_test_support::account::Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            11,
        );
        let state = account
            .app
            .store()
            .mailbox()
            .current_sync_state(account.id)
            .unwrap()
            .unwrap();
        let mut locator = state.own_authority.decode().unwrap();
        let mut routes = locator.routes.into_inner();
        let bad = routes[0].decode().unwrap().store.decode().unwrap();
        assert!(hub_net::IrohEndpointId::from_bytes(&bad.endpoint).is_err());
        let mut route = routes[1].decode().unwrap();
        let mut introduction = route.store.decode().unwrap();
        let endpoint = hub_net::IrohSecretKey::from_bytes(&[91; 32]).public();
        introduction.endpoint = *endpoint.as_bytes();
        introduction.signature = hub_store::mailbox::test_support::owner_service()
            .sign_persistent(
                PersistentDomain::StoreIntroduction,
                &[],
                &introduction.unsigned_bytes().unwrap(),
            )
            .unwrap();
        let good = introduction.store_id;
        route.store = CanonicalBytes::from_value(&introduction).unwrap();
        routes[1] = CanonicalBytes::from_value(&route).unwrap();
        locator.routes = BoundedVec::new(routes).unwrap();
        let access = verify_peer_mailbox_access(
            account.id,
            &state.root_bootstrap.decode().unwrap(),
            &locator,
        )
        .unwrap();
        let scoped = MailboxCatalog::default().with_peer_access(&access).unwrap();
        assert!(scoped.route(bad.store_id).is_none());
        assert_eq!(scoped.route(good).unwrap().endpoints(), &[endpoint]);
        let configured = account.app.mailbox_catalog().unwrap();
        let fallback = configured.route(bad.store_id).unwrap();
        let scoped = configured.with_peer_access(&access).unwrap();
        assert_eq!(
            scoped.route(bad.store_id).unwrap().endpoints(),
            fallback.endpoints()
        );
        account
            .app
            .configure_mailbox_catalog(MailboxCatalog::default())
            .unwrap();
        assert!(
            account.app.mailbox_catalog().is_ok(),
            "missing routes cannot prevent local continuation"
        );
    }
}
