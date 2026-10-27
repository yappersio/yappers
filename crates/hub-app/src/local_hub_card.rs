//! Device-signed live card ownership and bounded configured publication callers.
//! Live route composition is independent of mailbox placement and lookup secrets.
use crate::{
    AccountRebuildError, HubApp, ImportHubCardError, LocalDeviceNode,
    LocalDeviceRouteEnvelopeError, rebuild::load_governance,
};
use hub_core::{
    bounded::{BoundedString, LimitError},
    codec::{CanonicalWireError, encode_canonical_body},
    governance::GovernanceEnvelope,
    hub_card::HubCard,
    hub_card_governance_bootstrap::{
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES,
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count,
        derive_hub_card_governance_bootstrap_evidence_set_hash,
    },
    ids::{AccountId, MailboxRequestId},
    mailbox::{
        MAX_MAILBOX_COMMAND_LIFETIME_MS, MailboxAuthorizedRequest, MailboxError,
        MailboxResolverAuthority, MailboxResolverGovernancePage,
        MailboxResolverGovernancePageEnvelopes, MailboxResolverUpdateIntent,
        derive_mailbox_payload_hash,
    },
    manifest::{DirectAddresses, RelayUrls},
    wire::{MailboxOperation, MailboxOutcome, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle, EntropyError, EntropySource, OsEntropy};
use hub_net::{
    EndpointHintError, IrohEndpoint, IrohEndpointAddr, MailboxClient,
    protocols::mailbox::ClientError as MailboxClientError,
};
use hub_store::{
    GovernanceStoreError, HubCardStoreError, LocalIdentity, PairingBootstrapStoreError, StoreError,
};
use hub_viewbase::{CompleteGovernanceError, ManifestError, validate_complete_governance};
use std::collections::{BTreeMap, BTreeSet};
mod card;
mod prepare;
mod resolver;
use prepare::current_local_card;
use resolver::resolver_update_authority;

#[derive(Clone, Debug)]
/// Explicit legacy caller configuration, independent of signed live cards.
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
/// Successful publication retains the prepared card used by the caller.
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
    pub async fn publish_local_hub_card(
        &self,
        app: &HubApp,
        mailbox: &DefaultMailboxRoute,
        prepared: &PreparedLocalHubCard,
        now_ms: u64,
    ) -> Result<PublishedLocalHubCard, LocalHubCardError> {
        app.publish_local_hub_card_for_active_device(
            self.identity(),
            self.endpoint(),
            self.signing_device(),
            mailbox,
            prepared,
            now_ms,
        )
        .await
    }
}
impl HubApp {
    pub(crate) async fn publish_local_hub_card_for_active_device(
        &self,
        identity: LocalIdentity,
        endpoint: &IrohEndpoint,
        device: &DeviceKeyBundle,
        mailbox: &DefaultMailboxRoute,
        prepared: &PreparedLocalHubCard,
        now_ms: u64,
    ) -> Result<PublishedLocalHubCard, LocalHubCardError> {
        if self.store().local_identity()? != Some(identity) {
            return Err(LocalHubCardError::LocalIdentityMismatch);
        }
        let current = current_local_card(self, identity.account_id(), now_ms)?
            .ok_or(LocalHubCardError::LocalRouteUnavailable)?;
        if current != prepared.card {
            return Err(LocalHubCardError::PreparedCardStale);
        }

        let mut request_id = [0_u8; 16];
        OsEntropy.fill(&mut request_id)?;
        let request_id = MailboxRequestId::from_bytes(request_id);
        let (intent, pages) =
            resolver_update_authority(self, identity.account_id(), &current, request_id)?;
        let payload = encode_canonical_body(&intent)?;
        let command = device.sign_mailbox_device_command(
            hub_core::mailbox::MailboxDeviceCommandUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                operation: MailboxOperation::RESOLVER_UPDATE,
                request_id,
                account_id: identity.account_id(),
                device_id: identity.device_id(),
                device_generation: identity.device_generation(),
                manifest_id: current.unsigned.manifest_id,
                client_endpoint_id: identity.iroh_endpoint_id(),
                mailbox_inbox_id: current.unsigned.mailbox_inbox_id,
                issued_at_ms: now_ms,
                expires_at_ms: now_ms
                    .checked_add(MAX_MAILBOX_COMMAND_LIFETIME_MS)
                    .ok_or(LocalHubCardError::CommandExpiryOverflow)?,
                payload_hash: derive_mailbox_payload_hash(&payload),
            },
        )?;
        let request = match current.unsigned.inline_manifest_proof.clone() {
            Some(proof) => MailboxAuthorizedRequest::new(command, proof, &intent)?,
            None => MailboxAuthorizedRequest::new_without_manifest_proof(command, &intent)?,
        };
        let client = MailboxClient::new();
        let outcome = if pages.is_empty() {
            client
                .resolver_update(endpoint, mailbox.destination(), &request, &current)
                .await?
        } else {
            client
                .resolver_update_with_governance(
                    endpoint,
                    mailbox.destination(),
                    &request,
                    &current,
                    &pages,
                )
                .await?
        };
        if outcome.outcome != MailboxOutcome::ACCEPTED {
            if outcome.outcome == MailboxOutcome::REJECTED {
                self.request_root_reconcile_restore(identity);
            }
            return Err(LocalHubCardError::ResolverRejected(outcome.outcome));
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
    /// Current live card construction or complete signature binding failed.
    #[error(transparent)]
    Card(#[from] card::CardBuildError),
    #[error("local node and application identity differ")]
    LocalIdentityMismatch,
    #[error("local HubCard route is unavailable")]
    LocalRouteUnavailable,
    #[error("prepared HubCard is no longer the current local route")]
    PreparedCardStale,
    #[error("current governance frontier changed during HubCard preparation")]
    GovernanceFrontierMismatch,
    #[error("current governance proof does not fit the inline HubCard limit")]
    ManifestProofUnavailable,
    #[error("HubCard rotation epoch is exhausted")]
    RotationEpochExhausted,
    #[error("mailbox command expiry overflow")]
    CommandExpiryOverflow,
    #[error("mailbox resolver rejected HubCard publication with outcome {0:?}")]
    ResolverRejected(MailboxOutcome),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Mailbox(#[from] MailboxError),
    #[error(transparent)]
    MailboxClient(#[from] MailboxClientError),
    #[error(transparent)]
    EndpointHint(#[from] EndpointHintError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    GovernanceStore(#[from] GovernanceStoreError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    Rebuild(#[from] AccountRebuildError),
    #[error(transparent)]
    LocalBinding(#[from] LocalDeviceRouteEnvelopeError),
    #[error(transparent)]
    HubCardStore(#[from] HubCardStoreError),
    #[error(transparent)]
    PairingBootstrapStore(#[from] PairingBootstrapStoreError),
    #[error(transparent)]
    Import(#[from] ImportHubCardError),
}

#[cfg(test)]
mod tests;
