use std::{sync::Arc, time::SystemTime};

use hub_core::wire::ContactState;
use hub_net::{
    EndpointMode, IrohEndpoint, IrohEndpointAddr, IrohEndpointId, endpoint_addr_from_hints,
};
use hub_store::{LocalIdentity, TransportBindingSelector};

use crate::{
    AccountProtocolServer, AccountProtocolServerError, DefaultMailboxRoute, DeliveryRetryRoute,
    DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError, HubApp,
    LocalMailboxRouteError, MailboxInbox, MailboxInboxError, MailboxPollRuntime,
    MailboxPollRuntimeConfig, MailboxPollRuntimeError, ManifestRefreshRetryRoute,
    ManifestRefreshRetryRuntime, ManifestRefreshRetryRuntimeConfig,
    ManifestRefreshRetryRuntimeError,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountNetworkRouteReport {
    pub delivery_routes: u16,
    pub direct_only_peers: u16,
    pub unresolved_delivery_peers: u16,
    pub manifest_refresh_routes: u16,
    pub unresolved_manifest_devices: u16,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AccountNetworkRuntimeConfig {
    pub delivery_retry: DeliveryRetryRuntimeConfig,
    pub mailbox_poll: MailboxPollRuntimeConfig,
    pub manifest_refresh: ManifestRefreshRetryRuntimeConfig,
}

pub struct AccountNetworkRuntime {
    route_report: AccountNetworkRouteReport,
    delivery_retry: DeliveryRetryRuntime,
    mailbox_poll: MailboxPollRuntime,
    manifest_refresh: ManifestRefreshRetryRuntime,
    server: AccountProtocolServer,
}

impl AccountNetworkRuntime {
    pub async fn start(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: &DefaultMailboxRoute,
    ) -> Result<Self, AccountNetworkRuntimeError> {
        Self::start_with_config(app, mode, mailbox, AccountNetworkRuntimeConfig::default()).await
    }

    pub async fn start_with_config(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: &DefaultMailboxRoute,
        config: AccountNetworkRuntimeConfig,
    ) -> Result<Self, AccountNetworkRuntimeError> {
        let server =
            AccountProtocolServer::start_with_mailbox_route(Arc::clone(&app), mode, mailbox)
                .await?;
        match Self::start_backgrounds(app, &server, config) {
            Ok(backgrounds) => Ok(Self {
                route_report: backgrounds.route_report,
                delivery_retry: backgrounds.delivery_retry,
                mailbox_poll: backgrounds.mailbox_poll,
                manifest_refresh: backgrounds.manifest_refresh,
                server,
            }),
            Err(error) => {
                let _ = server.shutdown().await;
                Err(error)
            }
        }
    }

    fn start_backgrounds(
        app: Arc<HubApp>,
        server: &AccountProtocolServer,
        config: AccountNetworkRuntimeConfig,
    ) -> Result<AccountNetworkBackgrounds, AccountNetworkRuntimeError> {
        let identity = server.identity();
        let device = server.signing_device();
        let proof = app.current_manifest_proof(identity.account_id())?;
        let routes = build_routes(&app, identity, Arc::clone(&device), proof.clone())?;
        let endpoint = server.endpoint().clone();
        let inbound_events = server.connection_events();
        let delivery_retry = DeliveryRetryRuntime::spawn_with_connection_events(
            Arc::clone(&app),
            endpoint.clone(),
            routes.delivery,
            config.delivery_retry,
            inbound_events.clone(),
        )?;
        let manifest_refresh = ManifestRefreshRetryRuntime::spawn_with_connection_events(
            Arc::clone(&app),
            endpoint.clone(),
            Arc::clone(&device),
            routes.manifest_refresh,
            config.manifest_refresh,
            inbound_events,
        )?;
        let inbox = Arc::new(MailboxInbox::new(Arc::clone(&app), device, proof)?);
        let destinations = app.mailbox_poll_destinations(identity.account_id(), now_ms()?)?;
        let mailbox_poll =
            MailboxPollRuntime::spawn_many(inbox, endpoint, destinations, config.mailbox_poll)?;
        Ok(AccountNetworkBackgrounds {
            route_report: routes.report,
            delivery_retry,
            mailbox_poll,
            manifest_refresh,
        })
    }

    #[must_use]
    pub const fn identity(&self) -> LocalIdentity {
        self.server.identity()
    }

    #[must_use]
    pub fn endpoint_addr(&self) -> IrohEndpointAddr {
        self.server.endpoint_addr()
    }

    #[must_use]
    pub fn endpoint(&self) -> &IrohEndpoint {
        self.server.endpoint()
    }

    #[must_use]
    pub const fn route_report(&self) -> AccountNetworkRouteReport {
        self.route_report
    }

    pub async fn shutdown(self) -> Result<(), AccountNetworkRuntimeError> {
        let Self {
            delivery_retry,
            mailbox_poll,
            manifest_refresh,
            server,
            ..
        } = self;
        let mut failed = mailbox_poll.shutdown().await.is_err();
        failed |= manifest_refresh.shutdown().await.is_err();
        failed |= delivery_retry.shutdown().await.is_err();
        failed |= server.shutdown().await.is_err();
        if failed {
            return Err(AccountNetworkRuntimeError::Shutdown);
        }
        Ok(())
    }
}

struct AccountNetworkBackgrounds {
    route_report: AccountNetworkRouteReport,
    delivery_retry: DeliveryRetryRuntime,
    mailbox_poll: MailboxPollRuntime,
    manifest_refresh: ManifestRefreshRetryRuntime,
}

struct AccountNetworkRoutes {
    report: AccountNetworkRouteReport,
    delivery: Vec<DeliveryRetryRoute>,
    manifest_refresh: Vec<ManifestRefreshRetryRoute>,
}

fn build_routes(
    app: &HubApp,
    identity: LocalIdentity,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    proof: hub_core::manifest::ManifestProofBytes,
) -> Result<AccountNetworkRoutes, AccountNetworkRuntimeError> {
    let checkpoint = app.rebuild_account_view(identity.account_id())?;
    let validated_proof = crate::friend_ingress::validate_manifest_proof(&proof)
        .map_err(|error| AccountNetworkRuntimeError::ManifestProof(Box::new(error)))?;
    let mut delivery = Vec::new();
    let mut direct_only_peers = 0_u16;
    let mut unresolved_delivery_peers = 0_u16;
    for contact in checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| {
            contact.state == ContactState::PENDING || contact.state == ContactState::ACCEPTED
        })
    {
        let Some(snapshot) = app.store().hub_cards().current(contact.peer_account)? else {
            unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
            continue;
        };
        let Some(binding) = snapshot.transport_bindings().iter().min_by_key(|binding| {
            (
                binding.unsigned.device_id,
                binding.unsigned.device_generation,
                binding.unsigned.addressing_generation,
            )
        }) else {
            unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
            continue;
        };
        let Some(card) = snapshot.cards().first() else {
            unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
            continue;
        };
        let Some(direct) = binding_destination(binding) else {
            unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
            continue;
        };
        let mailbox = endpoint_addr_from_hints(
            card.unsigned.mailbox_service_endpoint_id,
            &card.unsigned.mailbox_service_direct_addresses,
            &card.unsigned.mailbox_service_relay_urls,
        );
        let route = DeliveryRetryRoute::new(
            app,
            identity.account_id(),
            contact.peer_account,
            direct,
            proof.clone(),
        )?;
        delivery.push(match mailbox {
            Ok(mailbox) => route.with_mailbox(app, mailbox, Arc::clone(&device))?,
            Err(_) => {
                direct_only_peers = direct_only_peers.saturating_add(1);
                route
            }
        });
    }

    let mut manifest_refresh = Vec::new();
    let mut unresolved_manifest_devices = 0_u16;
    for entry in validated_proof.manifest.id_body.active_devices.as_slice() {
        if entry.device_id == identity.device_id()
            && entry.device_generation == identity.device_generation()
        {
            continue;
        }
        let selector = TransportBindingSelector {
            account_id: identity.account_id(),
            device_id: entry.device_id,
            device_generation: entry.device_generation,
        };
        let Some(binding) = app.store().transport_bindings().get(selector)? else {
            unresolved_manifest_devices = unresolved_manifest_devices.saturating_add(1);
            continue;
        };
        let Some(destination) = binding_destination(&binding) else {
            unresolved_manifest_devices = unresolved_manifest_devices.saturating_add(1);
            continue;
        };
        manifest_refresh.push(ManifestRefreshRetryRoute::new(
            identity.account_id(),
            entry.device_id,
            entry.device_generation,
            destination,
        ));
    }

    let report = AccountNetworkRouteReport {
        delivery_routes: delivery.len() as u16,
        direct_only_peers,
        unresolved_delivery_peers,
        manifest_refresh_routes: manifest_refresh.len() as u16,
        unresolved_manifest_devices,
    };
    Ok(AccountNetworkRoutes {
        report,
        delivery,
        manifest_refresh,
    })
}

fn binding_destination(binding: &hub_core::manifest::TransportBinding) -> Option<IrohEndpointAddr> {
    endpoint_addr_from_hints(
        binding.unsigned.iroh_endpoint_id,
        &binding.unsigned.direct_addresses,
        &binding.unsigned.relay_urls,
    )
    .or_else(|_| {
        IrohEndpointId::from_bytes(binding.unsigned.iroh_endpoint_id.as_bytes())
            .map(IrohEndpointAddr::new)
            .map_err(|_| hub_net::EndpointHintError::InvalidEndpointId)
    })
    .ok()
}

fn now_ms() -> Result<u64, AccountNetworkRuntimeError> {
    let millis = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| AccountNetworkRuntimeError::ClockUnavailable)?
        .as_millis();
    u64::try_from(millis).map_err(|_| AccountNetworkRuntimeError::ClockOverflow)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountNetworkRuntimeError {
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
    #[error("account network runtime failed to shut down cleanly")]
    Shutdown,
    #[error(transparent)]
    Protocol(Box<AccountProtocolServerError>),
    #[error(transparent)]
    RebuildAccountView(#[from] crate::RebuildAccountViewError),
    #[error("local manifest proof is invalid: {0}")]
    ManifestProof(Box<crate::FriendIngressError>),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    TransportBinding(#[from] hub_store::TransportBindingStoreError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    DeliveryRetry(#[from] DeliveryRetryRuntimeError),
    #[error(transparent)]
    MailboxInbox(#[from] MailboxInboxError),
    #[error(transparent)]
    LocalMailboxRoute(#[from] LocalMailboxRouteError),
    #[error(transparent)]
    MailboxPoll(#[from] MailboxPollRuntimeError),
    #[error(transparent)]
    ManifestRefresh(#[from] ManifestRefreshRetryRuntimeError),
    #[error(transparent)]
    PairingRuntime(#[from] crate::PairingRuntimeError),
}

impl From<AccountProtocolServerError> for AccountNetworkRuntimeError {
    fn from(error: AccountProtocolServerError) -> Self {
        Self::Protocol(Box::new(error))
    }
}
