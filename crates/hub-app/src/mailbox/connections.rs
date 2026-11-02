//! Account-owned current slot connections through the shared client and trusted factory.
//! Callers admit a FetchOpportunity before setup. Dial, bounded blocking work and
//! Auth retain its single-flight lease/deadline; no authority fetch starts here.

use super::fetch::{FetchError, FetchLease, FetchOpportunity, FetchTransport};
use hub_core::{codec::CanonicalBytes, governance::GovernanceEnvelope, ids::AccountId};
use hub_crypto::{DeviceKeyBundle, EntropySource};
use hub_net::{
    IrohEndpoint,
    mailbox_catalog::{ConfiguredMailbox, MailboxCatalog},
    mailbox_probe::VerifiedStoreRoute,
    protocols::mailbox::{AuthenticatedReader, ClientError, MailboxClient, ReceivedFrames},
};
use hub_store::mailbox::{MailboxResult, control::PreparedSlot};
mod own;
use std::sync::Arc;
use tokio::sync::Semaphore;

mod discovery;
mod enrollment;
mod grant_replay;
mod publication;
mod push;
mod reconciliation;
pub(crate) mod recovery;

/// One account runtime's shared client/configuration and bounded setup lane.
/// The existing network owner constructs it once and drops it before its endpoint.
pub struct AccountMailboxConnections {
    account: AccountId,
    store: Arc<hub_store::Store>,
    device: Arc<DeviceKeyBundle>,
    catalog: Arc<MailboxCatalog>,
    client: MailboxClient,
    setup: Arc<Semaphore>,
    pairing: bool,
}

/// Authenticated slot connection retaining its exact local authority/control witness.
pub struct SlotConnection {
    _relay_trust: hub_net::AttemptRelayTrust,
    reader: AuthenticatedReader,
    prepared: Arc<PreparedSlot>,
    store: Arc<hub_store::Store>,
    device: Arc<DeviceKeyBundle>,
    setup: Arc<Semaphore>,
    account: AccountId,
}
impl SlotConnection {
    /// Replays the existing exact roster and refreshes Auth on applied/replay.
    /// Both exchanges share the original opportunity; FENCED grants no readiness.
    pub async fn republish_roster(
        &mut self,
        opportunity: &mut FetchOpportunity,
        entropy: &mut impl EntropySource,
    ) -> Result<hub_core::mailbox::replies::ControlReply, FetchError> {
        use hub_core::mailbox::{ops::FrameKind, replies::ControlState};
        self.recheck(opportunity).await?;
        let mut id = [0; 16];
        entropy.fill(&mut id)?;
        let exporter = *self.reader.session().binding().exporter();
        let store = Arc::clone(&self.store);
        let device = Arc::clone(&self.device);
        let prepared = Arc::clone(&self.prepared);
        let permit = tokio::time::timeout_at(
            opportunity.deadline(),
            Arc::clone(&self.setup).acquire_owned(),
        )
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| FetchError::Poisoned)?;
        let lease = opportunity.lease();
        let job = tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            prepared.roster_request(&store, &device, &exporter, id, FrameKind::SLOT_SET)
        });
        let request = tokio::time::timeout_at(opportunity.deadline(), job)
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(|_| FetchError::Poisoned)??;
        let reply = opportunity
            .publish_roster(self.reader.session(), id, FrameKind::SLOT_SET, &request)
            .await?;
        if matches!(reply.state, ControlState::APPLIED | ControlState::REPLAY) {
            self.refresh_auth(opportunity, entropy).await?;
        }
        Ok(reply)
    }

    /// Refreshes this exact reader's reconciliation hints under the original
    /// account lease, time limit and wire allowance after a control repush.
    pub async fn refresh_auth(
        &mut self,
        opportunity: &mut FetchOpportunity,
        entropy: &mut impl EntropySource,
    ) -> Result<(), FetchError> {
        self.recheck(opportunity).await?;
        let mut id = [0; 16];
        entropy.fill(&mut id)?;
        let exporter = *self.reader.session().binding().exporter();
        let store = Arc::clone(&self.store);
        let device = Arc::clone(&self.device);
        let prepared = Arc::clone(&self.prepared);
        let permit = tokio::time::timeout_at(
            opportunity.deadline(),
            Arc::clone(&self.setup).acquire_owned(),
        )
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| FetchError::Poisoned)?;
        let lease = opportunity.lease();
        let job = tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            prepared.authenticate(&store, &device, &exporter, id)
        });
        let auth = tokio::time::timeout_at(opportunity.deadline(), job)
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(|_| FetchError::Poisoned)??;
        self.reader = opportunity
            .authenticate(self.reader.session(), id, &auth)
            .await?;
        self.recheck(opportunity).await
    }
    /// Exact authenticated reader; each newly scheduled operation must first recheck local sources.
    pub fn reader(&self) -> &AuthenticatedReader {
        &self.reader
    }

    /// Checks that accepted local authority, identity, owner and roster are still current.
    /// Detached work retains the opportunity's single-flight lease until completion.
    pub async fn recheck(&self, opportunity: &FetchOpportunity) -> Result<(), FetchError> {
        if opportunity.account() != self.account {
            return Err(FetchError::Identity);
        }
        tokio::time::timeout_at(
            opportunity.deadline(),
            self.recheck_source(opportunity.lease()),
        )
        .await
        .map_err(|_| FetchError::Deadline)?
    }

    async fn recheck_source(&self, lease: FetchLease) -> Result<(), FetchError> {
        let permit = Arc::clone(&self.setup)
            .acquire_owned()
            .await
            .map_err(|_| FetchError::Poisoned)?;
        let store = Arc::clone(&self.store);
        let device = Arc::clone(&self.device);
        let prepared = Arc::clone(&self.prepared);
        let job = tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            prepared.recheck(&store, &device)
        });
        job.await
            .map_err(|_| FetchError::Poisoned)?
            .map_err(Into::into)
    }
}

impl FetchTransport for SlotConnection {
    type Reply = ReceivedFrames;

    fn store_id(&self) -> hub_core::mailbox::ids::StoreId {
        self.prepared.store_id()
    }

    async fn recheck(&self, lease: FetchLease) -> Result<(), FetchError> {
        self.recheck_source(lease).await
    }

    async fn exchange(
        &self,
        request: hub_core::mailbox::ops::MailboxFrame,
        count: usize,
        wire_bytes: usize,
    ) -> Result<Self::Reply, ClientError> {
        self.reader
            .session()
            .exchange_bounded(request, count, wire_bytes)
            .await
    }
}
impl AccountMailboxConnections {
    /// Captures application-owned account resources shared by pairing and normal runtime.
    pub(crate) fn with_account_resources(
        account: AccountId,
        store: Arc<hub_store::Store>,
        device: Arc<DeviceKeyBundle>,
        catalog: Arc<MailboxCatalog>,
        resources: &super::resources::AccountResources,
        pairing: bool,
    ) -> Self {
        Self {
            account,
            store,
            device,
            catalog,
            client: resources.client.clone(),
            setup: Arc::clone(&resources.setup),
            pairing,
        }
    }
    /// Captures the existing unlocked device and explicit installed/user-approved catalog.
    /// No endpoint, root key, timer or background runtime is created.
    pub fn new(
        account: AccountId,
        store: Arc<hub_store::Store>,
        device: Arc<DeviceKeyBundle>,
        catalog: Arc<MailboxCatalog>,
        client: MailboxClient,
    ) -> Self {
        Self {
            account,
            store,
            device,
            catalog,
            client,
            setup: Arc::new(Semaphore::new(2)),
            pairing: false,
        }
    }

    /// Explicit foreground slot setup for an installed, activated pairing before catch-up.
    /// The repository independently requires its exact durable pairing sources and ACT.
    /// This constructor does not finalize an account identity or enable history authoring.
    pub fn new_for_pairing(
        account: AccountId,
        store: Arc<hub_store::Store>,
        device: Arc<DeviceKeyBundle>,
        catalog: Arc<MailboxCatalog>,
        client: MailboxClient,
    ) -> Self {
        Self {
            pairing: true,
            ..Self::new(account, store, device, catalog, client)
        }
    }

    /// Connects only a fresh service-verified route already matched to configured trust.
    /// All work uses the opportunity admitted by the account's FetchCoordinator.
    /// Every detached blocking job keeps its permit and fetch lease after cancellation.
    pub async fn connect_slot(
        &self,
        opportunity: &mut FetchOpportunity,
        endpoint: &IrohEndpoint,
        route: &VerifiedStoreRoute,
        activation: Option<CanonicalBytes<GovernanceEnvelope, 2048>>,
        corrected_now_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<SlotConnection, FetchError> {
        if opportunity.account() != self.account {
            return Err(FetchError::Identity);
        }
        let configured = self
            .catalog
            .get(route.pin().store_id())
            .ok_or(FetchError::Identity)?;
        check_route(configured, route, corrected_now_ms)?;
        let pin = configured.pin();
        let account = self.account;
        let device = Arc::clone(&self.device);
        let pairing = self.pairing;
        let prepared = self
            .blocking(opportunity, move |store| {
                if pairing {
                    store.mailbox().prepare_pairing_slot(
                        account,
                        &device,
                        pin.store_id(),
                        pin.service_key(),
                        activation.ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?,
                    )
                } else {
                    store.mailbox().prepare_slot(
                        account,
                        &device,
                        pin.store_id(),
                        pin.service_key(),
                        activation,
                    )
                }
            })
            .await?;
        let destination = route.destination().map_err(|_| FetchError::Identity)?;
        let relay_trust = hub_net::trust_relays_for_attempt(
            endpoint.id(),
            destination.id,
            configured.trusted_relays().iter().cloned(),
        );
        let session = tokio::time::timeout_at(
            opportunity.deadline(),
            self.client.connect(endpoint, destination),
        )
        .await
        .map_err(|_| FetchError::Deadline)??;
        if session.binding().remote_endpoint() != &route.endpoint() {
            return Err(FetchError::Identity);
        }
        let prepared = Arc::new(prepared);
        let reader = self
            .authenticate_or_enroll(opportunity, &session, &prepared, entropy)
            .await?;
        let connection = SlotConnection {
            _relay_trust: relay_trust,
            reader,
            prepared,
            store: Arc::clone(&self.store),
            device: Arc::clone(&self.device),
            setup: Arc::clone(&self.setup),
            account: self.account,
        };
        connection.recheck(opportunity).await?;
        Ok(connection)
    }

    /// Closes only this shared mailbox client's pooled links before endpoint teardown.
    pub fn close_from(&self, endpoint: hub_net::IrohEndpointId) {
        self.client.close_from(endpoint);
    }

    async fn blocking<T: Send + 'static>(
        &self,
        opportunity: &FetchOpportunity,
        work: impl FnOnce(&hub_store::Store) -> MailboxResult<T> + Send + 'static,
    ) -> Result<T, FetchError> {
        let deadline = opportunity.deadline();
        let permit = tokio::time::timeout_at(deadline, Arc::clone(&self.setup).acquire_owned())
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(|_| FetchError::Poisoned)?;
        let lease = opportunity.lease();
        let store = Arc::clone(&self.store);
        let job = tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            work(&store)
        });
        tokio::time::timeout_at(deadline, job)
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(|_| FetchError::Poisoned)?
            .map_err(Into::into)
    }
}

fn check_route(
    configured: &ConfiguredMailbox,
    route: &VerifiedStoreRoute,
    now: u64,
) -> Result<(), FetchError> {
    if configured.pin() != route.pin()
        || now < route.descriptor().issued_at
        || now > route.descriptor().expires_at
    {
        return Err(FetchError::Identity);
    }
    Ok(())
}
