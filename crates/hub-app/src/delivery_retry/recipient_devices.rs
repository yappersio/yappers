//! Availability ordering is not authority. Every candidate below starts with
//! complete current peer-root evidence and an active stable endpoint binding.
use crate::HubApp;
use hub_core::{
    ids::{AccountId, DeviceId},
    limits::MAX_ACCOUNT_DEVICES,
    manifest::{ActiveDeviceEntry, DeviceManifest},
};
use hub_net::{IrohEndpoint, IrohEndpointAddr, endpoint_addr_from_device_route};
use hub_store::{DeviceRouteSelector, PeerDestinationStoreError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RefreshCandidate {
    pub(crate) device_id: DeviceId,
    pub(crate) generation: u32,
    pub(crate) destination: IrohEndpointAddr,
    pub(crate) issued_at_ms: Option<u64>,
}
pub(crate) fn current_manifest(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
) -> Result<DeviceManifest, PeerDestinationStoreError> {
    let (snapshot, guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(local, peer)?;
    let snapshot = snapshot.ok_or(PeerDestinationStoreError::CurrentAuthorityUnavailable)?;
    if snapshot.frontier.refresh_required {
        return Err(PeerDestinationStoreError::RefreshRequired);
    }
    guard
        .current_manifest()
        .cloned()
        .ok_or(PeerDestinationStoreError::CurrentAuthorityUnavailable)
}
/// P-DEVICE-CAP: the devices of `peer`'s `manifest` this device works for, at most
/// [`MAX_ACCOUNT_DEVICES`] (`hub_viewbase::served_devices`). Past the cap the peer governance
/// this device holds orders them; a manifest within it is served whole without reading it.
pub(crate) fn served_devices(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    manifest: &DeviceManifest,
) -> Vec<ActiveDeviceEntry> {
    if manifest.id_body.active_devices.len() <= MAX_ACCOUNT_DEVICES {
        return manifest.id_body.active_devices.as_slice().to_vec();
    }
    let governance = match app.store().peer_governance().snapshot(local, peer) {
        Ok(snapshot) => snapshot
            .map(|snapshot| snapshot.operations)
            .unwrap_or_default(),
        Err(error) => {
            tracing::debug!(?peer, ?error, "served devices: peer governance unreadable");
            Vec::new()
        }
    };
    hub_viewbase::served_devices(manifest, &governance)
}

pub(crate) fn refresh_candidates(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    now_ms: u64,
) -> Result<Vec<RefreshCandidate>, crate::DeliveryRetryError> {
    let manifest = current_manifest(app, local, peer)?;
    let served = served_devices(app, local, peer, &manifest);
    let mut result = Vec::with_capacity(served.len());
    let mut last_error = None;
    for entry in &served {
        let selector = DeviceRouteSelector {
            account_id: peer,
            device_id: entry.device_id,
            device_generation: entry.device_generation,
        };
        // One device's failure (a route issued too far ahead, a conflicted route) skips
        // that device only; it never takes the contact's other devices out of failover.
        let destination = app
            .store()
            .peer_destinations()
            .prepare_current_refresh_device(local, peer, selector)
            .and_then(|authority| {
                app.store()
                    .device_routes()
                    .resolve_peer_refresh_for_dial(&authority, now_ms)
            })
            .map_err(crate::DeliveryRetryError::from)
            .and_then(|selected| {
                let issued_at_ms = selected.route().map(|route| route.unsigned.issued_at_ms);
                endpoint_addr_from_device_route(selected.endpoint(), selected.route())
                    .map(|destination| (destination, issued_at_ms))
                    .map_err(crate::DeliveryRetryError::from)
            });
        let (destination, issued_at_ms) = match destination {
            Ok(destination) => destination,
            Err(error) => {
                tracing::debug!(
                    ?peer,
                    device = ?entry.device_id,
                    generation = entry.device_generation,
                    ?error,
                    "contact refresh: a current device is not a refresh candidate"
                );
                last_error = Some(error);
                continue;
            }
        };
        result.push(RefreshCandidate {
            device_id: entry.device_id,
            generation: entry.device_generation,
            destination,
            issued_at_ms,
        });
    }
    if result.is_empty() {
        return Err(last_error.unwrap_or(crate::DeliveryRetryError::PeerRouteUnavailable));
    }
    result.sort_by_key(|candidate| {
        (
            std::cmp::Reverse(candidate.issued_at_ms),
            candidate.device_id,
            candidate.generation,
        )
    });
    Ok(result)
}

/// Iroh 1.3 reports active address usage, a detached best-effort snapshot.
/// It only moves already-authorized candidates forward; it never admits one.
pub(crate) async fn prefer_active<T>(
    endpoint: &IrohEndpoint,
    values: Vec<T>,
    id: impl Fn(&T) -> iroh::EndpointId,
) -> Vec<T> {
    let mut ranked = Vec::with_capacity(values.len());
    for value in values {
        let active = endpoint.remote_info(id(&value)).await.is_some_and(|info| {
            info.addrs().any(|address| {
                matches!(address.usage(), iroh::endpoint::TransportAddrUsage::Active)
            })
        });
        ranked.push((active, value));
    }
    ranked.sort_by_key(|(active, _)| std::cmp::Reverse(*active));
    ranked.into_iter().map(|(_, value)| value).collect()
}
