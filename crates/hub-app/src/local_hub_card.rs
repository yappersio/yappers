//! Device-signed live card ownership and bounded configured publication callers.
//! Live route composition is independent of mailbox placement and lookup secrets.
use crate::{
    AccountRebuildError, HubApp, ImportHubCardError, LocalDeviceNode, LocalDeviceRouteEnvelopeError,
};
use hub_core::{bounded::LimitError, codec::CanonicalWireError, hub_card::HubCard};
use hub_crypto::{CryptoError, DeviceKeyBundle};
use hub_net::IrohEndpoint;
use hub_store::{GovernanceStoreError, HubCardStoreError, LocalIdentity, StoreError};
use hub_viewbase::{CompleteGovernanceError, ManifestError};
mod card;
mod prepare;
use prepare::current_local_card;

#[derive(Clone)]
/// Current durable device-signed live card, independent of lookup keys.
pub struct PreparedLocalHubCard {
    card: HubCard,
}

impl PreparedLocalHubCard {
    #[must_use]
    /// Exact current signed route card.
    pub const fn card(&self) -> &HubCard {
        &self.card
    }
}

impl std::fmt::Debug for PreparedLocalHubCard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedLocalHubCard")
            .field("account_id", &self.card.unsigned.account_id)
            .field("rotation_epoch", &self.card.unsigned.rotation_epoch)
            .finish()
    }
}

#[derive(Clone, Debug)]
/// Current authority has a confirmed source; missing mirrors keep retrying.
/// The prepared card separately retains this caller's current local live route.
pub struct PublishedLocalHubCard {
    prepared: PreparedLocalHubCard,
}

impl PublishedLocalHubCard {
    #[must_use]
    /// Prepared local card associated with this completed publication.
    pub const fn prepared(&self) -> &PreparedLocalHubCard {
        &self.prepared
    }
}

impl LocalDeviceNode {
    /// Publishes the current authority snapshot through configured mailbox sources.
    pub async fn publish_local_hub_card(
        &self,
        app: &HubApp,
        prepared: &PreparedLocalHubCard,
        now_ms: u64,
    ) -> Result<PublishedLocalHubCard, LocalHubCardError> {
        app.publish_local_hub_card_for_active_device(
            self.identity(),
            self.endpoint(),
            &self.shared_signing_device(),
            prepared,
            now_ms,
        )
        .await
    }
}
impl HubApp {
    /// Publishes this current account's frozen authority through configured slots.
    /// A prepared live card is not itself an admission or permanent-code capability.
    pub(crate) async fn publish_local_hub_card_for_active_device(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &std::sync::Arc<DeviceKeyBundle>,
        prepared: &PreparedLocalHubCard,
        now_ms: u64,
    ) -> Result<PublishedLocalHubCard, LocalHubCardError> {
        use crate::mailbox::authority::current::AuthorityPublishError;
        let report = self
            .publish_prepared_authority(identity, endpoint, device, prepared, now_ms)
            .await?;
        if report.authority_changed {
            self.signal_mailbox_work(identity.account_id());
            return Err(LocalHubCardError::Publication(Box::new(
                AuthorityPublishError::AuthorityChanged,
            )));
        }
        if report.published == 0
            || self
                .store()
                .mailbox()
                .confirmed_authority_locator(
                    identity.account_id(),
                    prepared.card.unsigned.manifest_id,
                )
                .is_err()
        {
            return Err(LocalHubCardError::Publication(Box::new(
                if report.owner_sync_needed {
                    AuthorityPublishError::Unreadable
                } else {
                    AuthorityPublishError::Pending
                },
            )));
        }
        Ok(PublishedLocalHubCard {
            prepared: prepared.clone(),
        })
    }
    /// One verified finite publication turn, including partial progress for the scheduler.
    pub(crate) async fn publish_prepared_authority(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &std::sync::Arc<DeviceKeyBundle>,
        prepared: &PreparedLocalHubCard,
        now_ms: u64,
    ) -> Result<crate::mailbox::authority::current::AuthorityPublishReport, LocalHubCardError> {
        use crate::mailbox::authority::current::{AuthorityPublishError, publish};
        if self.store().local_identity()? != Some(identity) {
            return Err(LocalHubCardError::LocalIdentityMismatch);
        }
        let current = current_local_card(self, identity.account_id(), now_ms)?
            .ok_or(LocalHubCardError::LocalRouteUnavailable)?;
        if current != prepared.card {
            return Err(LocalHubCardError::PreparedCardStale);
        }
        let resources = self
            .mailbox_resources
            .get(identity.account_id())
            .map_err(AuthorityPublishError::from)
            .map_err(|error| LocalHubCardError::Publication(Box::new(error)))?;
        let catalog = self
            .mailbox_catalog()
            .map_err(AuthorityPublishError::from)
            .map_err(|error| LocalHubCardError::Publication(Box::new(error)))?;
        let confirmed = || {
            self.store()
                .mailbox()
                .discovery_publication_confirmed(identity.account_id())
                .map_err(|error| {
                    LocalHubCardError::Publication(Box::new(AuthorityPublishError::from(error)))
                })
        };
        let before = confirmed()?;
        let result = publish(
            self,
            catalog,
            resources,
            endpoint,
            std::sync::Arc::clone(device),
            prepared.card.clone(),
            self.message_clock().now_ms(now_ms),
        )
        .await;
        if !before && confirmed()? {
            self.notify_account_state_changed(identity.account_id());
        }
        result.map_err(|error| LocalHubCardError::Publication(Box::new(error)))
    }
}
#[derive(Debug, thiserror::Error)]
pub enum LocalHubCardError {
    /// Current pinned record publication is pending or refused.
    #[error(transparent)]
    Publication(Box<crate::mailbox::authority::current::AuthorityPublishError>),
    /// Current live card construction or complete signature binding failed.
    #[error(transparent)]
    Card(#[from] card::CardBuildError),
    /// The endpoint's device is not the currently installed local identity.
    #[error("local node and application identity differ")]
    LocalIdentityMismatch,
    /// No current unexpired local card exists.
    #[error("local HubCard route is unavailable")]
    LocalRouteUnavailable,
    /// Another guarded route/card operation superseded the prepared value.
    #[error("prepared HubCard is no longer the current local route")]
    PreparedCardStale,
    /// The complete governance closure differs from its captured frontier.
    #[error("current governance frontier changed during HubCard preparation")]
    GovernanceFrontierMismatch,
    /// A configured address or canonical proof collection exceeded its bound.
    #[error(transparent)]
    Limit(#[from] LimitError),
    /// Current canonical framing is malformed or has unsupported semantics.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Existing device signatures or complete card bindings failed.
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    /// Local identity/storage could not be read or committed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Current governance source storage failed.
    #[error(transparent)]
    GovernanceStore(#[from] GovernanceStoreError),
    /// The complete account governance could not be validated.
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    /// No valid current account manifest can be projected.
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    /// Loading the current bounded governance closure failed.
    #[error(transparent)]
    Rebuild(#[from] AccountRebuildError),
    /// The provisional signed transport route could not be prepared atomically.
    #[error(transparent)]
    LocalBinding(#[from] LocalDeviceRouteEnvelopeError),
    /// Durable signed-card comparison or installation failed.
    #[error(transparent)]
    HubCardStore(#[from] HubCardStoreError),
    /// Existing validated card import/atomic route installation failed.
    #[error(transparent)]
    Import(#[from] ImportHubCardError),
}

impl LocalHubCardError {
    /// Words restore refreshes its recovery data after changed authority or unreadable access.
    pub(crate) fn authority_refresh_required(&self) -> bool {
        matches!(self, Self::Publication(error)
            if matches!(error.as_ref(), crate::mailbox::authority::current::AuthorityPublishError::AuthorityChanged
                | crate::mailbox::authority::current::AuthorityPublishError::Unreadable))
    }
}

/// Waits for the current account actor and foreground caller to confirm the same publication.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) async fn publish_for_test(app: &HubApp, network: &crate::AccountNetworkSupervisor) {
    let runtime = network.active_runtime().unwrap();
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let now = hub_core::time::unix_now_ms_saturating();
        let card = app.prepared_local_hub_card(now).unwrap().unwrap();
        if app
            .publish_prepared_authority(
                runtime.identity(),
                runtime.endpoint(),
                &runtime.signing_device(),
                &card,
                now,
            )
            .await
            .is_ok_and(|report| report.complete())
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < until,
            "actual publication must converge"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

#[cfg(test)]
mod tests;
