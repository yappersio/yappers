//! Device-signed live card ownership and bounded configured publication callers.
//! Live route composition is independent of mailbox placement and lookup secrets.
use crate::{
    AccountRebuildError, HubApp, ImportHubCardError, LocalDeviceNode, LocalDeviceRouteEnvelopeError,
};
use hub_core::{
    bounded::{BoundedString, LimitError},
    codec::CanonicalWireError,
    hub_card::HubCard,
    manifest::{DirectAddresses, RelayUrls},
};
use hub_crypto::{CryptoError, DeviceKeyBundle};
use hub_net::{IrohEndpoint, IrohEndpointAddr};
use hub_store::{GovernanceStoreError, HubCardStoreError, LocalIdentity, StoreError};
use hub_viewbase::{CompleteGovernanceError, ManifestError};
mod card;
mod prepare;
use prepare::current_local_card;

#[derive(Clone, Debug)]
/// Explicit caller configuration, independent of signed live cards.
pub struct DefaultMailboxRoute {
    destination: IrohEndpointAddr,
}

impl DefaultMailboxRoute {
    /// Validates configured address bounds without deriving authority from a card.
    pub fn from_endpoint_addr(destination: IrohEndpointAddr) -> Result<Self, LocalHubCardError> {
        let _direct_addresses =
            bounded_addresses(destination.ip_addrs().map(|address| address.to_string()))?;
        let _relay_urls = bounded_relays(destination.relay_urls().map(|relay| relay.to_string()))?;
        Ok(Self { destination })
    }

    /// Returns the explicitly configured destination.
    #[must_use]
    pub fn destination(&self) -> IrohEndpointAddr {
        self.destination.clone()
    }
}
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
/// Every named source confirmed the account's frozen current authority snapshot.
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
        use crate::mailbox_next::authority::current::{AuthorityPublishError, publish};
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
        let report = publish(
            self.shared_store(),
            catalog,
            resources,
            endpoint,
            std::sync::Arc::clone(device),
            prepared.card.clone(),
            self.message_clock().now_ms(now_ms),
        )
        .await
        .map_err(|error| LocalHubCardError::Publication(Box::new(error)))?;
        if report.authority_changed {
            return Err(LocalHubCardError::Publication(Box::new(
                AuthorityPublishError::AuthorityChanged,
            )));
        }
        if !report.complete() {
            return Err(LocalHubCardError::Publication(Box::new(
                AuthorityPublishError::Pending,
            )));
        }
        Ok(PublishedLocalHubCard {
            prepared: prepared.clone(),
        })
    }
}
fn bounded_addresses(values: impl Iterator<Item = String>) -> Result<DirectAddresses, LimitError> {
    let mut values = values
        .map(BoundedString::new)
        .collect::<Result<Vec<_>, _>>()?;
    values.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    values.dedup_by(|left, right| left.as_str() == right.as_str());
    DirectAddresses::new(values)
}

fn bounded_relays(values: impl Iterator<Item = String>) -> Result<RelayUrls, LimitError> {
    let mut values = values
        .map(BoundedString::new)
        .collect::<Result<Vec<_>, _>>()?;
    values.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    values.dedup_by(|left, right| left.as_str() == right.as_str());
    RelayUrls::new(values)
}

#[derive(Debug, thiserror::Error)]
pub enum LocalHubCardError {
    /// Current pinned record publication is pending or refused.
    #[error(transparent)]
    Publication(Box<crate::mailbox_next::authority::current::AuthorityPublishError>),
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
    /// Only an authenticated changed current head requests account-authority acquisition.
    pub(crate) fn authority_refresh_required(&self) -> bool {
        matches!(self, Self::Publication(error)
            if matches!(error.as_ref(), crate::mailbox_next::authority::current::AuthorityPublishError::AuthorityChanged))
    }
}

#[cfg(test)]
mod tests;
