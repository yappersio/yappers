use super::*;

#[derive(Clone)]
pub(crate) struct DeliveryManifestRefreshContext {
    pub(super) app: Arc<HubApp>,
    pub(super) local_device: Arc<DeviceKeyBundle>,
    pub(super) responder_device_id: DeviceId,
    pub(super) responder_device_generation: u32,
}

impl std::fmt::Debug for DeliveryManifestRefreshContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeliveryManifestRefreshContext")
            .field("responder_device_id", &self.responder_device_id)
            .field(
                "responder_device_generation",
                &self.responder_device_generation,
            )
            .finish_non_exhaustive()
    }
}

impl DeliveryManifestRefreshContext {
    pub(crate) fn new_for_prepared(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        peer: &hub_store::PreparedPeerDestinationAuthority,
        destination: &IrohEndpointAddr,
    ) -> Result<Self, DeliveryRetryError> {
        let local = app.current_manifest_authority(peer.local_account())?;
        let local_matches = local
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == local_device.device_id()
                    && entry.device_generation == local_device.generation()
                    && entry.signing_public_key == local_device.signing_key().public_key()
                    && entry.encryption_public_key == local_device.encryption_key().public_key()
            });
        let selector = peer.selector();
        let responder_matches = peer
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == selector.device_id
                    && entry.device_generation == selector.device_generation
                    && entry.iroh_endpoint_id.as_bytes() == destination.id.as_bytes()
                    && entry.iroh_endpoint_id == peer.stable_endpoint()
            });
        if !local_matches || !responder_matches {
            return Err(DeliveryRetryError::InvalidManifestRefreshContext);
        }
        Ok(Self {
            app,
            local_device,
            responder_device_id: selector.device_id,
            responder_device_generation: selector.device_generation,
        })
    }

    pub(crate) fn same_route_as(&self, other: &Self) -> bool {
        self.responder_device_id == other.responder_device_id
            && self.responder_device_generation == other.responder_device_generation
            && same_device_bundle(self.local_device.as_ref(), other.local_device.as_ref())
    }

    pub(crate) fn new(
        app: Arc<HubApp>,
        target: DeliveryRetryTarget<'_>,
        local_device: Arc<DeviceKeyBundle>,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
    ) -> Result<Self, DeliveryRetryError> {
        let authority = app.current_manifest_authority(target.local_account)?;
        let local_matches = authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == local_device.device_id()
                    && entry.device_generation == local_device.generation()
                    && entry.signing_public_key == local_device.signing_key().public_key()
                    && entry.encryption_public_key == local_device.encryption_key().public_key()
            });
        let peer = app
            .store()
            .hub_cards()
            .current(target.peer_account)?
            .ok_or(DeliveryRetryError::PeerRouteUnavailable)?;
        let responder_matches = peer
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == responder_device_id
                    && entry.device_generation == responder_device_generation
                    && entry.iroh_endpoint_id.as_bytes() == target.destination.id.as_bytes()
            });
        if !local_matches || !responder_matches {
            return Err(DeliveryRetryError::InvalidManifestRefreshContext);
        }
        Ok(Self {
            app,
            local_device,
            responder_device_id,
            responder_device_generation,
        })
    }

    /// Every current device of the peer an attempt dials, live links first, and whether any
    /// has one.
    pub(super) async fn current_peer_candidates(
        &self,
        endpoint: &IrohEndpoint,
        local_account: AccountId,
        peer_account: AccountId,
        now_ms: u64,
        configured_destination: &IrohEndpointAddr,
    ) -> Result<(Vec<IrohEndpointAddr>, bool), DeliveryRetryError> {
        let mut candidates =
            current_peer_delivery_candidates(&self.app, local_account, peer_account, now_ms)?;
        for candidate in &mut candidates {
            if candidate.destination.id == configured_destination.id {
                candidate
                    .destination
                    .addrs
                    .extend(configured_destination.addrs.iter().cloned());
            }
        }
        let (candidates, live) =
            recipient_devices::rank_active(endpoint, candidates, |candidate| {
                candidate.destination.id
            })
            .await;
        Ok((
            candidates
                .into_iter()
                .map(|candidate| candidate.destination)
                .collect(),
            live,
        ))
    }

    pub(super) fn current_peer_destination(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        now_ms: u64,
        configured_destination: Option<&IrohEndpointAddr>,
    ) -> Result<IrohEndpointAddr, DeliveryRetryError> {
        let current = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(DeliveryRetryError::PeerRouteUnavailable)?;
        let required_card = responder_current_card(
            current.cards(),
            self.responder_device_id,
            self.responder_device_generation,
        )
        .ok_or(DeliveryRetryError::PeerRouteUnavailable)?;
        current_peer_destination_for_card(
            &self.app,
            local_account,
            peer_account,
            now_ms,
            required_card,
            configured_destination,
        )
    }
}

pub(super) fn current_peer_manifest_id(
    app: &HubApp,
    peer_account: AccountId,
) -> Result<ManifestId, DeliveryRetryError> {
    app.store()
        .hub_cards()
        .current(peer_account)?
        .map(|snapshot| snapshot.manifest_id())
        .ok_or(DeliveryRetryError::PeerRouteUnavailable)
}

pub(crate) fn current_peer_destination(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    now_ms: u64,
    configured_destination: Option<&IrohEndpointAddr>,
) -> Result<IrohEndpointAddr, DeliveryRetryError> {
    let candidates = current_peer_delivery_candidates(app, local_account, peer_account, now_ms)?;
    let mut destination = candidates
        .into_iter()
        .next()
        .ok_or(DeliveryRetryError::PeerRouteUnavailable)?
        .destination;
    if let Some(configured_destination) = configured_destination
        && destination.id == configured_destination.id
    {
        destination
            .addrs
            .extend(configured_destination.addrs.iter().cloned());
    }
    Ok(destination)
}

pub(super) fn current_peer_delivery_candidates(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    now_ms: u64,
) -> Result<Vec<PeerDeliveryCandidate>, DeliveryRetryError> {
    let current = app
        .store()
        .hub_cards()
        .current(peer_account)?
        .ok_or(DeliveryRetryError::PeerRouteUnavailable)?;
    let served =
        recipient_devices::served_devices(app, local_account, peer_account, current.manifest());
    let mut candidates = Vec::with_capacity(served.len());
    for entry in &served {
        let prepared = app.store().peer_destinations().prepare_current_device(
            local_account,
            peer_account,
            hub_store::DeviceRouteSelector {
                account_id: peer_account,
                device_id: entry.device_id,
                device_generation: entry.device_generation,
            },
        )?;
        let (destination, issued_at_ms) = match app
            .store()
            .device_routes()
            .resolve_peer_failover_for_dial(&prepared, now_ms)
        {
            Ok(selected) => (
                endpoint_addr_from_device_route(selected.endpoint(), selected.route())?,
                selected.route().map(|route| route.unsigned.issued_at_ms),
            ),
            // P1.7: routes reach contacts only on demand, so a stored one is often stale.
            // The device is dialed by its endpoint id alone; iroh discovery finds it.
            Err(hub_store::PeerDestinationStoreError::DeviceRoute(
                hub_store::DeviceRouteStoreError::RouteExpired { .. }
                | hub_store::DeviceRouteStoreError::RouteGenerationConflicted { .. },
            )) => (
                endpoint_addr_from_device_route(entry.iroh_endpoint_id, None)?,
                None,
            ),
            Err(error) => return Err(error.into()),
        };
        candidates.push(PeerDeliveryCandidate {
            destination,
            issued_at_ms,
            published: current.cards().iter().any(|card| {
                card.unsigned.signer_device_id == entry.device_id
                    && card.unsigned.signer_device_generation == entry.device_generation
            }),
        });
    }
    candidates.sort_by_key(|candidate| {
        (
            std::cmp::Reverse(candidate.issued_at_ms),
            std::cmp::Reverse(candidate.published),
            candidate.destination.id,
        )
    });
    Ok(candidates)
}

#[derive(Clone)]
pub(super) struct PeerDeliveryCandidate {
    pub(super) destination: IrohEndpointAddr,
    pub(super) issued_at_ms: Option<u64>,
    pub(super) published: bool,
}

#[cfg(test)]
pub(super) fn ordered_current_cards(cards: &[HubCard]) -> Vec<&HubCard> {
    let mut ordered = cards.iter().collect::<Vec<_>>();
    ordered.sort_unstable_by_key(|card| {
        (
            card.unsigned.signer_device_id,
            card.unsigned.signer_device_generation,
        )
    });
    ordered
}

pub(crate) fn current_peer_destination_for_card(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    now_ms: u64,
    required_card: &HubCard,
    configured_destination: Option<&IrohEndpointAddr>,
) -> Result<IrohEndpointAddr, DeliveryRetryError> {
    current_peer_destination_inner(
        app,
        local_account,
        peer_account,
        now_ms,
        Some(required_card),
        configured_destination,
    )
}

pub(super) fn current_peer_destination_inner(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    now_ms: u64,
    required_card: Option<&HubCard>,
    configured_destination: Option<&IrohEndpointAddr>,
) -> Result<IrohEndpointAddr, DeliveryRetryError> {
    let authority = app.store().peer_destinations().prepare_current(
        local_account,
        peer_account,
        required_card,
    )?;
    let selected = app
        .store()
        .device_routes()
        .resolve_peer_for_dial(&authority, now_ms)?;
    let mut destination = endpoint_addr_from_device_route(selected.endpoint(), selected.route())?;
    if let Some(configured_destination) = configured_destination
        && destination.id == configured_destination.id
    {
        destination
            .addrs
            .extend(configured_destination.addrs.iter().cloned());
    }
    Ok(destination)
}

pub(super) fn responder_current_card(
    cards: &[HubCard],
    responder_device_id: DeviceId,
    responder_device_generation: u32,
) -> Option<&HubCard> {
    cards.iter().find(|card| {
        card.unsigned.signer_device_id == responder_device_id
            && card.unsigned.signer_device_generation == responder_device_generation
    })
}

/// Stored HubCards were already cryptographically validated. Continuity additionally
/// requires the exact original signing/encryption keys, generation and endpoint to remain
/// active in the complete current root, with the same inbox. It grants no direct authority.
pub(super) fn mailbox_card_is_current_capability(
    historical: &hub_core::manifest::DeviceManifest,
    current: &hub_core::manifest::DeviceManifest,
    card: &HubCard,
) -> bool {
    if current.id_body.account_id != card.unsigned.account_id
        || current.id_body.mailbox_inbox_id != card.unsigned.mailbox_inbox_id
    {
        return false;
    }
    let old = historical
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == card.unsigned.signer_device_id
                && entry.device_generation == card.unsigned.signer_device_generation
                && entry.signing_public_key == card.unsigned.signer_public_key
                && entry.iroh_endpoint_id == card.unsigned.iroh_endpoint_id
        });
    old.is_some_and(|old| {
        current
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry == old)
    })
}
